//! The dock: your pinned and open apps in a floating bar in the middle of one
//! edge of the screen (the bottom, unless moved), with a matching pill nearby for tray icons, battery and clock.
//! None of the three windows takes the focus, so the app you were in keeps it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::Networking::WinInet::InternetGetConnectedState;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, ReleaseCapture, SendInput,
    SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LBUTTON, VK_LWIN, VK_RBUTTON,
};
use windows_sys::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    APPBARDATA, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP,
    SHAppBarMessage, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use tern_win::apps::{self, Pin};

use crate::look::{CLEAREST, Edge, Look, SIZES};
use crate::menu::{self, Chip, Row};
use crate::motion;
use crate::paint::{Area, Canvas, Picture};
use crate::selfupdate;
use crate::snap;
use crate::themes::{self, Theme};
use crate::tray::{self, SEEN, Update};
use crate::{calendar, noticepanel, themepanel, wifipanel};
use crate::{
    extras, panel, pins, place, preview, quickpanel, quiet, signin, startmenu, strip, taskbar,
    taskview, welcome,
};

const CLASS: &str = "TernDock";
/// The title of the main window, by which `--quit` finds it.
const MAIN: &str = "TernDockMain";
const WM_MOUSELEAVE: u32 = 0x2A3;
/// Tenths of a second after starting. Twice, for programs slow to answer.
const ASK_FOR_ICONS: [u32; 2] = [8, 40];

// Sizes in pixels at 100% scaling.
const HEIGHT: i32 = 56;
const GAP: i32 = 6;
const CELL: i32 = 50;
const ICON: i32 = 38;
const PAD: i32 = 10;
/// How wide a name beside an upright dock can be.
const LABEL: i32 = 200;
/// Room above the dock for the name of what is under the pointer.
const TIP: i32 = 36;
const PILL: i32 = 42;
/// How much of the pill's end shows the desktop.
const EDGE_SLIVER: i32 = 12;
/// Room for icons to grow and hop above the dock.
const HEADROOM: i32 = 24;
/// The timer that looks around, and the one that draws frames while moving.
const LOOK: usize = 1;
const FRAME: usize = 2;
/// Win+Tab was pressed; the hook has a thread of its own, so it asks by message.
const WM_TASKS: u32 = WM_APP + 2;
const WM_QUICK: u32 = WM_APP + 3;
const WM_NOTICES: u32 = WM_APP + 4;
const WM_WIFI: u32 = WM_APP + 5;
const WM_THEMES: u32 = WM_APP + 6;

const SYMBOLS: &str = "Segoe Fluent Icons";
const BELL: &str = "\u{EA8F}";
const WORDS: &str = "Segoe UI";

/// Colours offered in the menu: the standard one first.
pub const PRESETS: [u32; 5] = [0x22_1E_2E, 0x10_10_14, 0x1E_2A_3A, 0x3A_1E_2E, 0xEC_EA_F2];

/// The buttons before the apps.
const FIXED: [(Target, &str); 3] = [
    (Target::Start, "Start"),
    (Target::Search, "Search"),
    (Target::TaskView, "Task view"),
];

/// The user's chosen size in percent.
static SIZE: AtomicU32 = AtomicU32::new(100);

/// The edge the dock is on, as its place in `Edge::ALL`.
static EDGE: AtomicU32 = AtomicU32::new(0);

pub fn edge() -> Edge {
    Edge::ALL[EDGE.load(Ordering::Relaxed) as usize % Edge::ALL.len()]
}

/// Takes the size and edge that everything else is measured from.
fn measure_from(look: Look) {
    SIZE.store(look.size, Ordering::Relaxed);
    let edge = Edge::ALL.iter().position(|&e| e == look.edge);
    EDGE.store(edge.unwrap_or(0) as u32, Ordering::Relaxed);
}

/// How far from its edge of the screen a menu has to open to miss the dock.
pub fn clearance() -> i32 {
    scaled(HEIGHT + GAP) + ui(8)
}

/// How far along a point of the dock's window is.
fn along(point: (i32, i32)) -> i32 {
    if edge().upright() { point.1 } else { point.0 }
}

/// The part of the screen the dock keeps to itself.
fn strip_area(tall: i32) -> RECT {
    let mut area = screen();
    match edge() {
        Edge::Bottom => area.top = area.bottom - tall,
        Edge::Top => area.bottom = area.top + tall,
        Edge::Left => area.right = area.left + tall,
        Edge::Right => area.left = area.right - tall,
    }
    area
}

/// Windows are asked for icons this big, to be shrunk smoothly.
const SOURCE: u32 = 256;

fn at_percent(size: i32, percent: u32) -> i32 {
    // SAFETY: takes nothing.
    let dpi = unsafe { GetDpiForSystem() } as i32;
    size * dpi * percent as i32 / (96 * 100)
}

/// A length on screen, following both Windows' scaling and the user's size.
pub fn scaled(size: i32) -> i32 {
    at_percent(size, SIZE.load(Ordering::Relaxed))
}

/// A length that follows Windows' scaling only, for menus.
pub fn ui(size: i32) -> i32 {
    at_percent(size, 100)
}

/// Text stops shrinking before it gets hard to read.
pub fn lettering(size: i32) -> i32 {
    at_percent(size, SIZE.load(Ordering::Relaxed).max(85))
}

#[derive(Clone, Debug, PartialEq)]
struct App {
    /// What stays the same while the program's windows come and go.
    key: String,
    name: String,
    /// The pinned shortcut, run when nothing is open.
    link: Option<PathBuf>,
    exe: PathBuf,
    /// Handle and title.
    windows: Vec<(isize, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Status {
    battery: Option<(u8, bool)>,
    volume: Option<(u32, bool)>,
    online: bool,
    date: String,
    time: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Start,
    Search,
    TaskView,
    App(usize),
    Tray,
    Network,
    Controls,
    Clock,
    Bell,
    /// Something the user put on the pill.
    Extra(usize),
    /// The sliver at the far end of the pill.
    Desktop,
    Icon(usize),
    /// The dock or pill itself.
    Blank,
}

#[derive(Default)]
struct Dock {
    windows: [isize; 3],
    look: Look,
    pins: Vec<Pin>,
    extras: Vec<PathBuf>,
    apps: Vec<App>,
    pictures: HashMap<String, Option<Picture>>,
    status: Status,
    /// Where things are in each window, for clicks.
    hits: [Vec<(Area, Target)>; 3],
    hover: Option<(usize, Target)>,
    panel: bool,
    front: isize,
    hidden: bool,
    ticks: u32,
    /// The pill's place on screen, and the middle of its `^` button.
    pill: Area,
    arrow: (i32, i32),
    /// Where the pointer is along the dock, in places from the first icon.
    pointer: f32,
    /// How strongly icons are grown, from 0 to 1.
    level: f32,
    /// Programs just started, and when.
    hopping: HashMap<String, Instant>,
    /// When the tray panel was opened.
    opened: Option<Instant>,
    /// Whether the frame timer is running.
    moving: bool,
    /// Our stand-in for Explorer's tray window.
    tray_window: isize,
    /// The unseen window over the rest of the reserved strip.
    strip: isize,
    /// A pinned icon being held down.
    drag: Option<Drag>,
}

#[derive(Clone, Copy)]
struct Drag {
    /// Which pin, and where the pointer went down.
    pin: usize,
    from: i32,
    /// Whether it has moved far enough to be a drag and not a click.
    moved: bool,
}

const BAR: usize = 0;
const PILL_WINDOW: usize = 1;
const PANEL: usize = 2;

/// The middle of the Start button on screen, as last drawn.
static START_AT: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];

pub fn start_at() -> (i32, i32) {
    (
        START_AT[0].load(Ordering::Relaxed),
        START_AT[1].load(Ordering::Relaxed),
    )
}

thread_local! {
    static DOCK: RefCell<Dock> = RefCell::default();
}

/// Open windows grouped under pins first, then in the order first seen.
fn group(pins: &[Pin], open: &[apps::Window], before: &[App]) -> Vec<App> {
    let mut found: Vec<App> = pins
        .iter()
        .map(|pin| App {
            key: pin.link.to_string_lossy().into_owned(),
            name: pin.name.clone(),
            link: Some(pin.link.clone()),
            exe: pin.target.clone(),
            windows: Vec::new(),
        })
        .collect();
    let mut loose: Vec<App> = Vec::new();
    for window in open {
        let entry = (window.handle, window.title.clone());
        if let Some(n) = pins.iter().position(|p| p.owns(window)) {
            found[n].windows.push(entry);
            continue;
        }
        let key = window
            .id
            .clone()
            .unwrap_or_else(|| window.exe.to_string_lossy().to_lowercase());
        if let Some(app) = loose.iter_mut().find(|a| a.key == key) {
            app.windows.push(entry);
            continue;
        }
        let name = window.exe.file_stem().unwrap_or_default();
        loose.push(App {
            name: name.to_string_lossy().into_owned(),
            key,
            link: None,
            exe: window.exe.clone(),
            windows: vec![entry],
        });
    }
    // Windows lists front to back, which would shuffle them at every click.
    loose.sort_by_key(|a| {
        before
            .iter()
            .position(|b| b.key == a.key)
            .unwrap_or(usize::MAX)
    });
    for app in found.iter_mut().chain(&mut loose) {
        app.windows.sort_by_key(|w| w.0);
    }
    found.extend(loose);
    found
}

/// What to run to show Blinkseek: its own installer's copy, or the Store's.
fn blinkseek() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let exe = local.join("Programs\\Blinkseek\\blinkseek.exe");
    if exe.is_file() {
        return Some(exe);
    }
    // A Store app keeps a folder named after its package.
    let packages = std::fs::read_dir(local.join("Packages")).ok()?;
    packages
        .flatten()
        .find_map(|entry| store_app(&entry.file_name().to_string_lossy()))
}

/// The address of Blinkseek in a package folder of this name, if it is its.
fn store_app(package: &str) -> Option<PathBuf> {
    let (name, _) = package.rsplit_once('_')?;
    let ours = name.to_ascii_lowercase().ends_with("blinkseek");
    ours.then(|| format!("shell:AppsFolder\\{package}!Blinkseek").into())
}

/// Offers Blinkseek from the Store, once, to someone who doesn't have it.
fn offer_blinkseek() {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return;
    };
    let asked = PathBuf::from(appdata).join("Tern\\blinkseek-asked");
    if asked.exists() {
        return;
    }
    // Asked on another thread, so the dock doesn't wait for the answer.
    std::thread::spawn(move || {
        let text = tray::wide(
            "The dock's search uses Blinkseek, which isn't installed.\n\n\
             Look for it in the Microsoft Store? Without it, Windows' own search opens.",
        );
        let title = tray::wide("Tern dock");
        // SAFETY: both strings are null terminated.
        let answer = unsafe {
            MessageBoxW(
                null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND,
            )
        };
        if answer == IDYES {
            launch(Path::new("ms-windows-store://search/?query=Blinkseek"));
        }
        let folder = asked.parent().map(std::fs::create_dir_all);
        if folder.is_some_and(|made| made.is_ok()) {
            // Losing this only means asking again.
            let _ = std::fs::write(asked, "");
        }
    });
}

/// Windows can give a small program's icon as a few pixels in the middle of the
/// big canvas, which then draws as a speck. This cuts out the visible part and
/// fits it into the square, keeping its shape.
fn fitted(image: tern_win::thumbs::Image, side: i32) -> (Picture, Area) {
    let (w, h) = (image.width, image.height);
    let mut bounds = (w, h, 0, 0);
    for (i, pixel) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
        if pixel[3] >= 128 {
            let (x, y) = (i % w, i / w);
            bounds = (
                bounds.0.min(x),
                bounds.1.min(y),
                bounds.2.max(x + 1),
                bounds.3.max(y + 1),
            );
        }
    }
    let (x0, y0, x1, y1) = bounds;
    if x1 <= x0 || y1 <= y0 {
        let whole = Area {
            x: 0,
            y: 0,
            w: side,
            h: side,
        };
        return (Picture::from_rgba(w, h, image.rgba), whole);
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut cropped = Vec::with_capacity(cw * ch * 4);
    for y in y0..y1 {
        let start = (y * w + x0) * 4;
        cropped.extend_from_slice(&image.rgba[start..start + cw * 4]);
    }
    let scale = side as f32 / cw.max(ch) as f32;
    let (dw, dh) = (
        (cw as f32 * scale).round() as i32,
        (ch as f32 * scale).round() as i32,
    );
    let place = Area {
        x: (side - dw) / 2,
        y: (side - dh) / 2,
        w: dw,
        h: dh,
    };
    (Picture::from_rgba(cw, ch, cropped), place)
}

impl Dock {
    fn app_picture(&mut self, app: &App) -> Option<Picture> {
        self.pictures
            .entry(app.key.clone())
            .or_insert_with(|| {
                // A store app's program file has no icon of its own.
                let source = match &app.link {
                    Some(link) => link.clone(),
                    None if app.key.contains('!') => {
                        format!("shell:AppsFolder\\{}", app.key).into()
                    }
                    None => app.exe.clone(),
                };
                let image = tern_win::thumbs::load(&source, SOURCE, true)?;
                // Big enough for the largest it is drawn, so frames stay cheap.
                let side = (scaled(ICON) as f32 * (1.0 + motion::GROW)).ceil() as i32;
                let canvas = Canvas::new(side, side)?;
                let (picture, place) = fitted(image, side);
                canvas.picture(&picture, place);
                Some(canvas.into_picture())
            })
            .clone()
    }

    /// The icon of something on the pill.
    fn extra_picture(&mut self, path: &Path) -> Option<Picture> {
        self.app_picture(&App {
            key: path.to_string_lossy().into_owned(),
            name: String::new(),
            link: Some(path.to_path_buf()),
            exe: PathBuf::new(),
            windows: Vec::new(),
        })
    }

    /// Draws the user's own things, each in its place, and records where.
    fn draw_extras(&mut self, canvas: &Canvas, place: impl Fn(i32) -> Area) -> Vec<(Area, Target)> {
        let side = scaled(22);
        let mut hits = Vec::new();
        for (n, path) in self.extras.clone().iter().enumerate() {
            let area = place(n as i32);
            if self.lit(PILL_WINDOW, Target::Extra(n)) {
                canvas.fill(area, self.look.corner(scaled(10)), self.look.ink(28));
            }
            let at = Area {
                x: area.x + (area.w - side) / 2,
                y: area.y + (area.h - side) / 2,
                w: side,
                h: side,
            };
            match self.extra_picture(path) {
                Some(picture) => canvas.picture(&picture, at),
                None => canvas.text(at, "\u{E8FC}", SYMBOLS, scaled(14), self.look.ink(200)),
            }
            hits.push((area, Target::Extra(n)));
        }
        hits
    }

    /// Saves what is on the pill and shows it.
    fn extras_changed(&mut self) {
        extras::save(&self.extras);
        self.draw();
    }

    fn lit(&self, window: usize, target: Target) -> bool {
        self.hover == Some((window, target))
    }

    fn draw(&mut self) {
        self.draw_bar();
        self.draw_pill();
        self.draw_panel();
    }

    fn surface(&self, canvas: &Canvas, area: Area, radius: i32) {
        let radius = self.look.corner(radius);
        canvas.fill(area, radius, self.look.surface(0));
        canvas.outline(area, radius, self.look.ink(55));
    }

    /// The pointer's effect, if animations are wanted.
    fn grown(&self, n: usize) -> f32 {
        if self.look.animate {
            motion::scale(n, self.pointer, self.level)
        } else {
            1.0
        }
    }

    fn draw_bar(&mut self) {
        let edge = edge();
        let upright = edge.upright();
        let (cell, icon, pad, height) = (scaled(CELL), scaled(ICON), scaled(PAD), scaled(HEIGHT));
        let tip = scaled(TIP);
        let headroom = scaled(HEADROOM);
        let count = self.apps.len() + FIXED.len();
        let widths: Vec<i32> = (0..count)
            .map(|n| (cell as f32 * self.grown(n)).round() as i32)
            .collect();
        let width = widths.iter().sum::<i32>() + pad * 2;
        // Room for a long name over the first or last icon, and for growth.
        let spare = scaled(120);
        // The window keeps one size, so the pointer's place in it is steady.
        let long = count as i32 * cell + pad * 2 + spare * 2;
        // Names sit beyond the icons: above or below them, or to one side.
        let room = if upright { scaled(LABEL) } else { tip };
        let thick = height + headroom + room;
        let size = if upright {
            (thick, long)
        } else {
            (long, thick)
        };
        let Some(canvas) = Canvas::new(size.0, size.1) else {
            return;
        };
        let rect = |along, long, depth, thick| place::rect(edge, size, along, long, depth, thick);
        let start = (long - width) / 2;
        let bar = rect(start, width, 0, height);
        self.surface(&canvas, bar, scaled(19));
        let mut hits = vec![(bar, Target::Blank)];
        let mut name = None;
        let mut left = start + pad;
        // Icons stand on one line and grow away from the edge from it.
        let floor = (height - icon) / 2 + scaled(2);
        for (n, &wide) in widths.iter().enumerate() {
            let target = FIXED
                .get(n)
                .map_or_else(|| Target::App(n - FIXED.len()), |f| f.0);
            let scale = self.grown(n);
            let size = (icon as f32 * scale).round() as i32;
            let app = (n >= FIXED.len()).then(|| self.apps[n - FIXED.len()].clone());
            let hop = app
                .as_ref()
                .and_then(|a| self.hopping.get(&a.key))
                .filter(|_| self.look.animate)
                .map_or(0, |since| {
                    (motion::hop(since.elapsed().as_secs_f32()) * icon as f32) as i32
                });
            let at = left;
            let picture = rect(at + (wide - size) / 2, size, floor + hop, size);
            // How far out this icon reaches.
            let reach = height.max(floor + hop + size);
            left += wide;
            hits.push((rect(at, wide, 0, reach), target));
            let lit = self.lit(BAR, target);
            if lit {
                // Growing shows what is pointed at; without it, a tint does.
                if !self.look.animate {
                    let inner = rect(
                        at + scaled(2),
                        wide - scaled(4),
                        scaled(5),
                        height - scaled(10),
                    );
                    canvas.fill(inner, self.look.corner(scaled(10)), self.look.ink(28));
                }
                name = FIXED.get(n).map(|f| (picture, reach, f.1.to_owned()));
            }
            let ink = self.look.ink(235);
            let symbol = |value| canvas.text(picture, value, SYMBOLS, size * 2 / 3, ink);
            match target {
                Target::Start => {
                    // Four squares.
                    let side = size * 2 / 7;
                    let gap = scaled(2).max(1);
                    let x = picture.x + (size - side * 2 - gap) / 2;
                    let y = picture.y + (size - side * 2 - gap) / 2;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let square = Area {
                            x: x + dx * (side + gap),
                            y: y + dy * (side + gap),
                            w: side,
                            h: side,
                        };
                        canvas.fill(square, 1, 0xFF4C_B4F5);
                    }
                }
                Target::Search => symbol("\u{E721}"),
                Target::TaskView => symbol("\u{E7C4}"),
                _ => {
                    let Some(app) = app else { continue };
                    match self.app_picture(&app) {
                        Some(found) => canvas.picture(&found, picture),
                        None => symbol("\u{E8FC}"),
                    }
                    if !app.windows.is_empty() {
                        let active = app.windows.iter().any(|w| w.0 == self.front);
                        let long = if active { scaled(16) } else { scaled(5) };
                        let dot = rect(at + (wide - long) / 2, long, scaled(3), scaled(4));
                        let color = if active {
                            self.look.accent()
                        } else {
                            self.look.ink(215)
                        };
                        canvas.fill(dot, scaled(2), color);
                    }
                    // Its windows, when on show, say what it is.
                    if lit && preview::shown().as_ref() != Some(&app.key) {
                        name = Some((picture, reach, app.name));
                    }
                }
            }
        }
        if let Some((over, reach, name)) = name {
            let size_of_text = lettering(13);
            let most = if upright { room - scaled(8) } else { spare * 2 };
            let wide = (canvas.measure(&name, WORDS, size_of_text) + scaled(20)).min(most);
            let tall = tip - scaled(8);
            let depth = reach + scaled(6);
            let area = if upright {
                rect(over.y + (over.h - tall) / 2, tall, depth, wide)
            } else {
                let x = (over.x + over.w / 2 - wide / 2).clamp(0, canvas.width - wide);
                rect(x, wide, depth.min(thick - tall), tall)
            };
            canvas.fill(area, self.look.corner(scaled(9)), self.look.surface(20));
            canvas.outline(area, scaled(9), self.look.ink(55));
            canvas.text(area, &name, WORDS, size_of_text, self.look.ink(240));
        }
        let screen = screen();
        let gap = scaled(GAP);
        let (mut x, mut y) = (
            screen.left + (screen.right - screen.left - canvas.width) / 2,
            // An upright dock is centred in what the pill leaves free.
            screen.top + (screen.bottom - screen.top - self.pill.h - canvas.height) / 2,
        );
        match edge {
            Edge::Bottom => y = screen.bottom - gap - canvas.height,
            Edge::Top => y = screen.top + gap,
            Edge::Left => x = screen.left + gap,
            Edge::Right => x = screen.right - gap - canvas.width,
        }
        if let Some((area, _)) = hits.iter().find(|h| h.1 == Target::Start) {
            START_AT[0].store(x + area.x + area.w / 2, Ordering::Relaxed);
            START_AT[1].store(y + area.y + area.h / 2, Ordering::Relaxed);
        }
        self.hits[BAR] = hits;
        canvas.show(self.windows[BAR] as HWND, x, y);
    }

    /// Where along the dock a point of its window is, in places.
    fn place(&self, at: i32) -> f32 {
        let count = (self.apps.len() + FIXED.len()) as i32;
        let cell = scaled(CELL);
        // The window is centred on the icons at rest.
        let width = count * cell + scaled(PAD) * 2 + scaled(120) * 2;
        let first = (width - count * cell) / 2;
        (at - first) as f32 / cell as f32
    }

    /// Where the icons should be heading: grown under the pointer, else at rest.
    fn target_level(&self) -> f32 {
        // Not on a blank part: growing there would slide an icon under a click.
        let over = self
            .hover
            .is_some_and(|(window, target)| window == BAR && target != Target::Blank);
        if over && self.look.animate { 1.0 } else { 0.0 }
    }

    /// Draws the next frame. False once nothing is moving any more.
    fn step(&mut self) -> bool {
        let target = self.target_level();
        let resting = self.level;
        self.level = motion::ease(self.level, target);
        self.hopping.retain(|key, since| {
            let started = self
                .apps
                .iter()
                .any(|a| a.key == *key && !a.windows.is_empty());
            !started && since.elapsed().as_secs_f32() < motion::HOPPING
        });
        let opening = self
            .opened
            .is_some_and(|at| at.elapsed().as_secs_f32() < motion::OPENING);
        self.draw_bar();
        if self.opened.is_some() {
            self.draw_panel();
            if !opening {
                self.opened = None;
            }
        }
        resting != target || self.level != target || !self.hopping.is_empty() || opening
    }

    /// The place among the pins that a point along the dock falls on.
    fn pin_at(&self, at: i32) -> usize {
        (self.place(at).floor() as isize - FIXED.len() as isize).max(0) as usize
    }

    /// Saves the pins and shows them.
    fn pins_changed(&mut self) {
        pins::save(&self.pins);
        self.look_around();
        self.draw();
    }

    /// The pointer moving with a pinned icon held. True once it is a drag.
    fn drag_to(&mut self, at: i32) -> bool {
        let Some(mut drag) = self.drag else {
            return false;
        };
        // SAFETY: takes a constant.
        drag.moved |= (at - drag.from).abs() > unsafe { GetSystemMetrics(SM_CXDRAG) }.max(6);
        if drag.moved {
            let to = self.pin_at(at).min(self.pins.len().saturating_sub(1));
            if pins::shift(&mut self.pins, drag.pin, to) {
                drag.pin = to;
                self.look_around();
                self.draw();
            }
        }
        self.drag = Some(drag);
        drag.moved
    }

    /// What to show for a program's open windows, and where.
    fn preview_of(&mut self, key: &str) -> Option<preview::Request> {
        let n = self.apps.iter().position(|a| a.key == key)?;
        let app = self.apps[n].clone();
        if app.windows.is_empty() {
            return None;
        }
        let (area, _) = *self.hits[BAR].iter().find(|(_, t)| *t == Target::App(n))?;
        let mut bar = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: fills the rectangle for our own window.
        unsafe { GetWindowRect(self.windows[BAR] as HWND, &mut bar) };
        // Clear of the tallest a grown icon reaches.
        let out = scaled(GAP + HEIGHT + 16);
        let screen = screen();
        let level = (
            bar.left + area.x + area.w / 2,
            bar.top + area.y + area.h / 2,
        );
        let anchor = match edge() {
            Edge::Bottom => (level.0, screen.bottom - out),
            Edge::Top => (level.0, screen.top + out),
            Edge::Left => (screen.left + out, level.1),
            Edge::Right => (screen.right - out, level.1),
        };
        Some(preview::Request {
            key: app.key.clone(),
            icon: self.app_picture(&app),
            windows: app.windows,
            anchor,
            look: self.look,
        })
    }

    /// Opens, updates or closes the window previews. Returns what to show, for
    /// the caller to do once the dock is no longer borrowed.
    fn peek(&mut self, changed: bool) -> Option<Option<preview::Request>> {
        if self.hidden || self.panel || self.drag.is_some() {
            return preview::shown().map(|_| None);
        }
        let over = if preview::under_pointer() {
            preview::Over::Preview
        } else {
            match self.hover {
                Some((BAR, Target::App(n))) => self
                    .apps
                    .get(n)
                    .filter(|a| !a.windows.is_empty())
                    .map_or(preview::Over::Elsewhere, |a| preview::Over::Icon(&a.key)),
                _ => preview::Over::Elsewhere,
            }
        };
        match preview::step(over) {
            preview::Step::Show(key) => Some(self.preview_of(&key)),
            preview::Step::Hide => Some(None),
            // A window may have closed, or changed its title.
            preview::Step::Keep if changed => preview::shown().map(|key| self.preview_of(&key)),
            preview::Step::Keep => None,
        }
    }

    /// Starts the frame timer if it isn't running.
    fn move_on(&mut self) {
        if !std::mem::replace(&mut self.moving, true) {
            // SAFETY: a timer on our own window, stopped once all is still.
            unsafe { SetTimer(self.windows[BAR] as HWND, FRAME, 15, None) };
        }
    }

    fn draw_pill(&mut self) {
        if edge().upright() {
            return self.draw_upright_pill();
        }
        let height = scaled(PILL);
        let size = lettering(13);
        let symbol = scaled(16);
        let step = lettering(30);
        let Some(ruler) = Canvas::new(1, 1) else {
            return;
        };
        let status = self.status.clone();
        let clock = format!("{}  {}", status.date, status.time);
        let clock_wide = ruler.measure(&clock, WORDS, size) + scaled(16);
        let percent = status
            .battery
            .map(|(level, _)| format!("{level}%"))
            .unwrap_or_default();
        let percent_wide = if percent.is_empty() {
            0
        } else {
            ruler.measure(&percent, WORDS, size) + scaled(2)
        };
        let battery_wide = if status.battery.is_some() {
            step + percent_wide
        } else {
            0
        };
        let controls_wide = step * 2 + battery_wide + scaled(8);
        let margin = scaled(10);
        let sliver = scaled(EDGE_SLIVER);
        let own = step * self.extras.len() as i32;
        let width = margin + step + own + controls_wide + clock_wide + step + sliver + scaled(4);
        let Some(canvas) = Canvas::new(width, height) else {
            return;
        };
        let whole = Area {
            x: 0,
            y: 0,
            w: width,
            h: height,
        };
        self.surface(&canvas, whole, height / 2);
        let part = |x, w| Area {
            x,
            y: scaled(4),
            w,
            h: height - scaled(8),
        };
        let tray = part(margin, step);
        // The Wi-Fi icon is its own button; sound and battery share one.
        let icons = part(tray.x + tray.w + own, controls_wide);
        let network = part(icons.x + scaled(4), step);
        let controls = part(network.x + network.w, icons.w - step - scaled(4));
        let time = part(icons.x + icons.w, clock_wide);
        let bell = part(time.x + time.w, step);
        let desktop = part(bell.x + bell.w, sliver);
        for (area, target) in [
            (tray, Target::Tray),
            (network, Target::Network),
            (controls, Target::Controls),
            (time, Target::Clock),
            (bell, Target::Bell),
            (desktop, Target::Desktop),
        ] {
            let open = target == Target::Tray && self.panel;
            if open || self.lit(PILL_WINDOW, target) {
                canvas.fill(area, self.look.corner(scaled(10)), self.look.ink(28));
            }
        }
        let ink = self.look.ink(240);
        // Points to where the panel will open, or back.
        let arrow = if self.panel == (edge() == Edge::Bottom) {
            "\u{E70D}"
        } else {
            "\u{E70E}"
        };
        canvas.text(tray, arrow, SYMBOLS, scaled(12), ink);
        let at = |n: i32| part(icons.x + scaled(4) + step * n, step);
        canvas.text(at(0), network_symbol(status.online), SYMBOLS, symbol, ink);
        canvas.text(at(1), speaker_symbol(status.volume), SYMBOLS, symbol, ink);
        if let Some((level, charging)) = status.battery {
            canvas.text(at(2), battery_symbol(level, charging), SYMBOLS, symbol, ink);
            let words = part(at(2).x + step - scaled(2), percent_wide + scaled(4));
            canvas.text(words, &percent, WORDS, size, ink);
        }
        canvas.text(time, &clock, WORDS, size, ink);
        canvas.text(bell, BELL, SYMBOLS, symbol, ink);
        let mark = Area {
            x: desktop.x + sliver / 2,
            y: height / 4,
            w: scaled(2).max(1),
            h: height / 2,
        };
        canvas.fill(mark, 1, self.look.ink(90));
        self.hits[PILL_WINDOW] = vec![
            (whole, Target::Blank),
            (tray, Target::Tray),
            (network, Target::Network),
            (controls, Target::Controls),
            (time, Target::Clock),
            (bell, Target::Bell),
            (desktop, Target::Desktop),
        ];
        let mine = self.draw_extras(&canvas, |n| part(tray.x + tray.w + step * n, step));
        self.hits[PILL_WINDOW].extend(mine);
        let screen = screen();
        let x = screen.right - scaled(GAP) - width;
        // Level with the middle of the dock.
        let inset = scaled(GAP) + (scaled(HEIGHT) - height) / 2;
        let y = match edge() {
            Edge::Top => screen.top + inset,
            _ => screen.bottom - inset - height,
        };
        self.show_pill(&canvas, x, y, tray);
    }

    /// The pill under an upright dock: the same things, one above the other.
    fn draw_upright_pill(&mut self) {
        let width = scaled(HEIGHT);
        let (step, pad) = (lettering(28), scaled(6));
        let (small, symbol) = (lettering(11), scaled(16));
        let status = self.status.clone();
        let battery = if status.battery.is_some() {
            step + lettering(14)
        } else {
            0
        };
        let controls_tall = step * 2 + battery;
        let time_tall = lettering(32);
        let sliver = scaled(EDGE_SLIVER);
        let own = step * self.extras.len() as i32;
        let height = pad * 2 + step + own + controls_tall + time_tall + step + sliver;
        let Some(canvas) = Canvas::new(width, height) else {
            return;
        };
        let whole = Area {
            x: 0,
            y: 0,
            w: width,
            h: height,
        };
        self.surface(&canvas, whole, scaled(19));
        let part = |y, h| Area {
            x: scaled(4),
            y,
            w: width - scaled(8),
            h,
        };
        let tray = part(pad, step);
        let icons = part(tray.y + tray.h + own, controls_tall);
        let network = part(icons.y, step);
        let controls = part(icons.y + step, icons.h - step);
        let time = part(icons.y + icons.h, time_tall);
        let bell = part(time.y + time.h, step);
        let desktop = part(bell.y + bell.h, sliver);
        for (area, target) in [
            (tray, Target::Tray),
            (network, Target::Network),
            (controls, Target::Controls),
            (time, Target::Clock),
            (bell, Target::Bell),
            (desktop, Target::Desktop),
        ] {
            let open = target == Target::Tray && self.panel;
            if open || self.lit(PILL_WINDOW, target) {
                canvas.fill(area, self.look.corner(scaled(10)), self.look.ink(28));
            }
        }
        let ink = self.look.ink(240);
        let arrow = if self.panel == (edge() == Edge::Left) {
            "\u{E76B}"
        } else {
            "\u{E76C}"
        };
        canvas.text(tray, arrow, SYMBOLS, scaled(12), ink);
        let at = |n: i32| part(icons.y + step * n, step);
        canvas.text(at(0), network_symbol(status.online), SYMBOLS, symbol, ink);
        canvas.text(at(1), speaker_symbol(status.volume), SYMBOLS, symbol, ink);
        if let Some((level, charging)) = status.battery {
            canvas.text(at(2), battery_symbol(level, charging), SYMBOLS, symbol, ink);
            let words = part(at(2).y + step - scaled(2), lettering(14));
            canvas.text(words, &format!("{level}%"), WORDS, small, ink);
        }
        // The strip is narrow: the whole width, and only what fits in it.
        let half = time.h / 2;
        let line = |y| Area {
            x: 0,
            y,
            w: width,
            h: half,
        };
        let (clock, day) = (short_time(&status.time), short_date(&status.date));
        canvas.text(line(time.y), clock, WORDS, small, ink);
        canvas.text(line(time.y + half), &day, WORDS, small, ink);
        canvas.text(bell, BELL, SYMBOLS, symbol, ink);
        let mark = Area {
            x: width / 4,
            y: desktop.y + sliver / 2,
            w: width / 2,
            h: scaled(2).max(1),
        };
        canvas.fill(mark, 1, self.look.ink(90));
        self.hits[PILL_WINDOW] = vec![
            (whole, Target::Blank),
            (tray, Target::Tray),
            (network, Target::Network),
            (controls, Target::Controls),
            (time, Target::Clock),
            (bell, Target::Bell),
            (desktop, Target::Desktop),
        ];
        let mine = self.draw_extras(&canvas, |n| part(tray.y + tray.h + step * n, step));
        self.hits[PILL_WINDOW].extend(mine);
        let screen = screen();
        let x = match edge() {
            Edge::Left => screen.left + scaled(GAP),
            _ => screen.right - scaled(GAP) - width,
        };
        self.show_pill(&canvas, x, screen.bottom - scaled(GAP) - height, tray);
    }

    /// Puts the pill there and remembers where it and its `^` are.
    fn show_pill(&mut self, canvas: &Canvas, x: i32, y: i32, tray: Area) {
        canvas.show(self.windows[PILL_WINDOW] as HWND, x, y);
        self.pill = Area {
            x,
            y,
            w: canvas.width,
            h: canvas.height,
        };
        self.arrow = (x + tray.x + tray.w / 2, y + tray.y + tray.h / 2);
        // Where programs are told their tray icon is.
        tray::set_anchor(Some(RECT {
            left: x + tray.x,
            top: y + tray.y,
            right: x + tray.x + tray.w,
            bottom: y + tray.y + tray.h,
        }));
    }

    fn draw_panel(&mut self) {
        let window = self.windows[PANEL] as HWND;
        let icons = tray_icons();
        if !self.panel || icons.is_empty() || self.hidden {
            self.hits[PANEL].clear();
            // SAFETY: our own window.
            unsafe { ShowWindow(window, SW_HIDE) };
            return;
        }
        let (cell, picture, pad) = (scaled(42), scaled(20), scaled(PAD));
        let across = 5.min(icons.len() as i32);
        let down = (icons.len() as i32 + across - 1) / across;
        let Some(canvas) = Canvas::new(across * cell + pad * 2, down * cell + pad * 2) else {
            return;
        };
        let whole = Area {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        self.surface(&canvas, whole, scaled(16));
        let mut hits = vec![(whole, Target::Blank)];
        for (n, (_, handle)) in icons.iter().enumerate() {
            let here = Area {
                x: pad + (n as i32 % across) * cell,
                y: pad + (n as i32 / across) * cell,
                w: cell,
                h: cell,
            };
            hits.push((here, Target::Icon(n)));
            if self.lit(PANEL, Target::Icon(n)) {
                canvas.fill(here, self.look.corner(scaled(10)), self.look.ink(28));
            }
            if let Some(found) = Picture::from_icon(*handle as HICON) {
                // An icon made close to the right size is sharpest left alone.
                let own = found.width();
                let side = if (own - picture).abs() * 5 <= picture {
                    own
                } else {
                    picture
                };
                let area = Area {
                    x: here.x + (cell - side) / 2,
                    y: here.y + (cell - side) / 2,
                    w: side,
                    h: side,
                };
                canvas.picture(&found, area);
            }
        }
        self.hits[PANEL] = hits;
        let screen = screen();
        // Fades and rises into place.
        let open = self
            .opened
            .map_or(1.0, |at| motion::opening(at.elapsed().as_secs_f32()));
        let rise = ((1.0 - open) * scaled(14) as f32) as i32;
        // Opens beyond the pill, centred on the `^` button, never off screen.
        let edge = edge();
        let (middle, pill) = (self.arrow, self.pill);
        let gap = scaled(GAP);
        let anchor = match edge {
            Edge::Bottom => (middle.0, pill.y - gap),
            Edge::Top => (middle.0, pill.y + pill.h + gap),
            Edge::Left => (pill.x + pill.w + gap, middle.1),
            Edge::Right => (pill.x - gap, middle.1),
        };
        let (x, y) = place::popup(
            edge,
            (screen.right, screen.bottom),
            0,
            gap,
            anchor,
            (canvas.width, canvas.height),
        );
        let (x, y) = match edge {
            Edge::Bottom => (x, y + rise),
            Edge::Top => (x, y - rise),
            Edge::Left => (x - rise, y),
            Edge::Right => (x + rise, y),
        };
        canvas.show_faded(window, x, y, (open * 255.0) as u8);
        // SAFETY: our own window, shown without taking the focus.
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
    }

    fn target(&self, window: usize, x: i32, y: i32) -> Option<Target> {
        // Later entries lie on top of the blank surface.
        self.hits[window]
            .iter()
            .rev()
            .find(|(area, _)| area.holds(x, y))
            .map(|&(_, target)| target)
    }

    fn read_status() -> Status {
        // SAFETY: each call fills the structure given to it.
        let (power, online) = unsafe {
            let mut power: SYSTEM_POWER_STATUS = std::mem::zeroed();
            let known = GetSystemPowerStatus(&mut power) != 0;
            let mut flags = 0;
            let online = InternetGetConnectedState(&mut flags, 0) != 0;
            (known.then_some(power), online)
        };
        let battery = power
            // 128 means there is none, and 255 that it isn't known.
            .filter(|p| p.BatteryFlag & 128 == 0 && p.BatteryLifePercent <= 100)
            .map(|p| (p.BatteryLifePercent, p.ACLineStatus == 1));
        let (date, time) = tern_win::locale::clock(SystemTime::now());
        Status {
            battery,
            volume: apps::volume(),
            online,
            date,
            time,
        }
    }

    /// Takes the latest look at the windows and the status. True when something
    /// changed.
    fn look_around(&mut self) -> bool {
        let Some(looked) = LOOKED.lock().ok().and_then(|l| l.clone()) else {
            return false;
        };
        let mut owner = 0;
        // SAFETY: a stale handle leaves the number at zero.
        unsafe { GetWindowThreadProcessId(looked.front as HWND, &mut owner) };
        let front = if owner == std::process::id() {
            self.front
        } else {
            looked.front
        };
        let found = group(&self.pins, &looked.open, &self.apps);
        let changed = front != self.front || found != self.apps || looked.status != self.status;
        (self.front, self.apps, self.status) = (front, found, looked.status);
        changed
    }
}

/// What the dock reads about the desktop. A worker thread takes it, so a
/// program that stops answering cannot hold the dock still.
#[derive(Clone, Default)]
struct Looked {
    front: isize,
    open: Vec<apps::Window>,
    status: Status,
}

static LOOKED: Mutex<Option<Looked>> = Mutex::new(None);
/// How often the worker looks. The dock takes each look on its next tick.
const LOOK_EVERY: Duration = Duration::from_millis(100);

fn read_desktop() -> Looked {
    Looked {
        front: apps::foreground(),
        open: apps::windows(),
        status: Dock::read_status(),
    }
}

fn publish(looked: Looked) {
    if let Ok(mut slot) = LOOKED.lock() {
        *slot = Some(looked);
    }
}

/// The time without its `am` or `pm`.
fn short_time(time: &str) -> &str {
    time.split_whitespace().next().unwrap_or_default()
}

/// The day and month alone: `29 Dec` from `Tue 29 Dec`, `29-12` from `29-12-2026`.
fn short_date(date: &str) -> String {
    let words: Vec<&str> = date.split_whitespace().collect();
    match words.len() {
        3.. => words[words.len() - 2..].join(" "),
        2 => date.to_owned(),
        _ => date
            .rsplit_once(['/', '-', '.'])
            .map_or(date, |(day, _)| day)
            .to_owned(),
    }
}

fn network_symbol(online: bool) -> &'static str {
    if online { "\u{E701}" } else { "\u{F384}" }
}

fn speaker_symbol(volume: Option<(u32, bool)>) -> &'static str {
    match volume {
        Some((_, true)) | None => "\u{E74F}",
        Some((0, _)) => "\u{E992}",
        Some((1..=33, _)) => "\u{E993}",
        Some((34..=66, _)) => "\u{E994}",
        Some(_) => "\u{E995}",
    }
}

fn battery_symbol(level: u8, charging: bool) -> &'static str {
    const PLAIN: [&str; 11] = [
        "\u{E850}", "\u{E851}", "\u{E852}", "\u{E853}", "\u{E854}", "\u{E855}", "\u{E856}",
        "\u{E857}", "\u{E858}", "\u{E859}", "\u{E83F}",
    ];
    const CHARGING: [&str; 11] = [
        "\u{E85A}", "\u{E85B}", "\u{E85C}", "\u{E85D}", "\u{E85E}", "\u{E85F}", "\u{E860}",
        "\u{E861}", "\u{E862}", "\u{E83E}", "\u{EA93}",
    ];
    let step = usize::from(level.min(100) + 5) / 10;
    if charging {
        CHARGING[step]
    } else {
        PLAIN[step]
    }
}

/// The tray icons for the panel. The pill shows volume and battery itself.
fn tray_icons() -> Vec<(Update, isize)> {
    strip::shown()
        .into_iter()
        .filter(|(icon, _)| {
            !(matches!(icon.id, 100 | 1225)
                && tray::program(icon.window).eq_ignore_ascii_case("explorer.exe"))
        })
        .collect()
}

/// The whole of the main screen.
fn screen() -> RECT {
    // SAFETY: takes nothing.
    let (right, bottom) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    RECT {
        left: 0,
        top: 0,
        right,
        bottom,
    }
}

/// Whether a game or video covers the whole of the main screen.
fn covered(ours: &[isize; 3]) -> bool {
    // SAFETY: each call accepts any handle; the structures carry their sizes.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_null() || ours.contains(&(front as isize)) || front == GetShellWindow() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(front, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        if matches!(
            class.as_str(),
            "Progman" | "WorkerW" | "XamlExplorerHostIslandWindow"
        ) {
            return false;
        }
        let mut rect: RECT = std::mem::zeroed();
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = size_of::<MONITORINFO>() as u32;
        let on = MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(front, &mut rect) == 0 || GetMonitorInfoW(on, &mut monitor) == 0 {
            return false;
        }
        let all = monitor.rcMonitor;
        // `MONITORINFOF_PRIMARY`: the dock is only there.
        monitor.dwFlags & 1 != 0
            && rect.left <= all.left
            && rect.top <= all.top
            && rect.right >= all.right
            && rect.bottom >= all.bottom
    }
}

/// Sends key presses (true) and releases (false), in order, tagged as ours so the
/// Windows key hook ignores them. Returns how many Windows took: fewer than all
/// of them means it refused, as it does for an elevated window in front.
pub fn send(keys: &[(u16, bool)]) -> u32 {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(key, down)| {
            // SAFETY: a zeroed input is valid, and the keyboard member is filled in.
            unsafe {
                let mut input: INPUT = std::mem::zeroed();
                input.r#type = INPUT_KEYBOARD;
                input.Anonymous.ki.wVk = key;
                input.Anonymous.ki.dwFlags = if down { 0 } else { KEYEVENTF_KEYUP };
                input.Anonymous.ki.dwExtraInfo = crate::winkey::TAG;
                input
            }
        })
        .collect();
    // SAFETY: well formed inputs.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    }
}

/// Holds each key in turn, then lets them go.
pub fn press(keys: &[u16]) {
    let down = keys.iter().map(|&k| (k, true));
    let up = keys.iter().rev().map(|&k| (k, false));
    send(&down.chain(up).collect::<Vec<_>>());
}

pub fn launch(path: &Path) {
    launch_with(path, "");
}

fn launch_with(path: &Path, args: &str) {
    // Starting a program can take a while; the dock keeps answering meanwhile.
    let (path, args) = (path.to_path_buf(), args.to_owned());
    std::thread::spawn(move || {
        let args = tray::wide(&args);
        let path = tray::wide(&path.to_string_lossy());
        let verb = tray::wide("open");
        // SAFETY: both strings are null terminated.
        unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                path.as_ptr(),
                args.as_ptr(),
                null(),
                SW_SHOWNORMAL,
            )
        };
    });
}

/// Blinkseek opens its box when started again, or closes it if open. Without
/// it, Windows' search.
pub fn search() {
    match blinkseek() {
        Some(exe) => {
            // It may only take the front if we let it.
            // SAFETY: any process may be named; -1 means whichever asks.
            unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            launch_with(&exe, "--toggle");
        }
        None => press(&[VK_LWIN, u16::from(b'S')]),
    }
}

pub fn screen_size() -> (i32, i32) {
    let area = screen();
    (area.right, area.bottom)
}

pub fn rect_at(x: i32, y: i32, size: (i32, i32)) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + size.0,
        bottom: y + size.1,
    }
}

/// The middle of the pill on screen.
pub fn pill_at() -> (i32, i32) {
    let pill = DOCK.with_borrow(|d| d.pill);
    (pill.x + pill.w / 2, pill.y + pill.h / 2)
}

/// Asks the dock to show or hide its task view, from any thread.
pub fn ask_for_tasks() -> bool {
    ask(WM_TASKS)
}

pub fn ask_for_quick() -> bool {
    ask(WM_QUICK)
}

pub fn ask_for_wifi() -> bool {
    ask(WM_WIFI)
}

pub fn ask_for_themes() -> bool {
    ask(WM_THEMES)
}

pub fn ask_for_notices() -> bool {
    ask(WM_NOTICES)
}

/// Whether a dock is up, in this process or another.
pub fn running() -> bool {
    let (class, title) = (tray::wide(CLASS), tray::wide(MAIN));
    // SAFETY: both strings are null terminated.
    !unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) }.is_null()
}

fn ask(message: u32) -> bool {
    let (class, title) = (tray::wide(CLASS), tray::wide(MAIN));
    // SAFETY: both strings are null terminated.
    unsafe {
        let window = FindWindowW(class.as_ptr(), title.as_ptr());
        !window.is_null() && PostMessageW(window, message, 0, 0) != 0
    }
}

/// Shows a menu at the pointer and returns the number of the line chosen.
fn menu(rows: Vec<Row>, look: Look) -> usize {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: fills the point.
    unsafe { GetCursorPos(&mut at) };
    menu::show(rows, look, (at.x, at.y))
}

/// The built-in themes, four to a row.
fn theme_rows(look: Look) -> impl Iterator<Item = Row> {
    let chips: Vec<Chip> = themes::BUILT_IN
        .iter()
        .enumerate()
        .map(|(n, (name, theme))| {
            let worn = theme.keeping_size(look).is_worn(look);
            chip(themes::FIRST_ID + n, name, None, worn)
        })
        .collect();
    let mut rows = Vec::new();
    for (n, four) in chips.chunks(4).enumerate() {
        rows.push(Row::Choices {
            label: if n == 0 { "Theme" } else { "" },
            chips: four.to_vec(),
        });
    }
    rows.into_iter()
}

fn chip(id: usize, text: &str, color: Option<u32>, selected: bool) -> Chip {
    Chip {
        id,
        text: text.to_owned(),
        color,
        selected,
    }
}

fn switch_row(id: usize, glyph: &'static str, label: &str, on: bool) -> Row {
    Row::Item {
        id,
        glyph,
        label: label.to_owned(),
        switch: Some(on),
        danger: false,
        key: None,
    }
}

/// A row that is red when pointed at.
fn danger_row(id: usize, glyph: &'static str, label: &str) -> Row {
    Row::Item {
        id,
        glyph,
        label: label.to_owned(),
        switch: None,
        danger: true,
        key: None,
    }
}

/// The page of everything about how the dock looks.
const LOOK_PAGE: usize = 6;
/// Opens the theme editor.
const THEMES_ID: usize = 7;
const UPDATE_ID: usize = 310;
const AUTO_UPDATE_ID: usize = 311;

fn settings_rows(look: Look) -> Vec<Row> {
    let mut rows: Vec<Row> = theme_rows(look).collect();
    rows.extend([
        menu::item(THEMES_ID, "\u{E790}", "Theme editor"),
        menu::item(LOOK_PAGE, "\u{E7C4}", "Size, place and animations"),
        Row::Rule,
        switch_row(4, "\u{E7E8}", "Start at sign-in", look.signin),
        menu::item(quiet::ENTRY, "\u{E713}", "Quiet Windows"),
        menu::item(300, "\u{E946}", "Welcome and look"),
        menu::item(
            UPDATE_ID,
            "\u{E896}",
            selfupdate::available().map_or_else(
                || format!("Check for updates ({})", selfupdate::VERSION),
                |v| format!("Update to Tern {v}"),
            ),
        ),
        switch_row(
            AUTO_UPDATE_ID,
            "\u{E72C}",
            "Look for updates daily",
            selfupdate::automatic(),
        ),
        Row::Rule,
        danger_row(301, "\u{E7BA}", "Give me Windows back"),
        danger_row(3, "\u{E711}", "Quit the dock"),
    ]);
    rows
}

fn look_rows(look: Look) -> Vec<Row> {
    let mut colors: Vec<Chip> = PRESETS
        .iter()
        .enumerate()
        .map(|(n, &c)| chip(3000 + n, "", Some(c), look.color == c))
        .collect();
    colors.push(chip(THEMES_ID, "+", None, !PRESETS.contains(&look.color)));
    let sizes = [60, 75, 90, 100, 125, 150]
        .map(|p| chip(2000 + p as usize, &p.to_string(), None, look.size == p))
        .into();
    let solid = [100, 85, 70, 55, CLEAREST]
        .map(|p| chip(1000 + p as usize, &format!("{p}%"), None, look.opacity == p))
        .into();
    let edges = Edge::ALL
        .iter()
        .enumerate()
        .map(|(n, &e)| chip(EDGE_IDS + n, e.name(), None, look.edge == e))
        .collect();
    let mut rows: Vec<Row> = theme_rows(look).collect();
    rows.extend([
        Row::Choices {
            label: "Colour",
            chips: colors,
        },
        Row::Choices {
            label: "Size",
            chips: sizes,
        },
        Row::Choices {
            label: "How solid",
            chips: solid,
        },
        Row::Choices {
            label: "Side of the screen",
            chips: edges,
        },
        switch_row(5, "\u{E768}", "Animations", look.animate),
        Row::Rule,
        menu::item(themes::SAVE_ID, "\u{E74E}", "Save this look as a theme"),
        menu::item(themes::LOAD_ID, "\u{E8B7}", "Load a theme file"),
    ]);
    rows
}

const EDGE_IDS: usize = 600;

/// The menu for the dock as a whole.
fn settings_menu(owner: HWND) {
    let look = DOCK.with_borrow(|d| d.look);
    let chosen = menu(settings_rows(look), look);
    match chosen {
        LOOK_PAGE => look_page(owner),
        THEMES_ID => themepanel::toggle(look),
        // Its questions wait, so away from the dock.
        UPDATE_ID => drop(std::thread::spawn(selfupdate::check_now)),
        AUTO_UPDATE_ID => selfupdate::set_automatic(!selfupdate::automatic()),
        quiet::ENTRY => quiet::open(look),
        4 => {
            start_at_signin(!look.signin);
            wear(Look {
                signin: !look.signin,
                ..look
            });
        }
        // SAFETY: leaves the message loop on this thread.
        3 => unsafe { PostQuitMessage(0) },
        300 | 301 => {
            let opening = match chosen {
                300 => welcome::Opening::Reopened,
                _ => welcome::Opening::GiveBack,
            };
            // Giving Windows back has the dock closing; nothing more to do.
            if let welcome::Outcome::Keep(kept) = welcome::open(look, opening) {
                wear(kept);
            }
        }
        _ => {
            if let Some(wanted) = chosen_look(look, chosen) {
                wear(wanted);
            }
        }
    }
}

/// Stays open while choices are tried, until it is left.
fn look_page(owner: HWND) {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: fills the point.
    unsafe { GetCursorPos(&mut at) };
    loop {
        let look = DOCK.with_borrow(|d| d.look);
        let chosen = menu::show(look_rows(look), look, (at.x, at.y));
        match chosen {
            0 => return,
            THEMES_ID => return themepanel::toggle(look),
            themes::SAVE_ID => return save_theme(owner, look),
            themes::LOAD_ID => return load_theme(owner, look),
            _ => {
                if let Some(wanted) = chosen_look(look, chosen) {
                    wear(wanted);
                }
            }
        }
    }
}

/// The look that a choice about looks asks for, if it is one.
fn chosen_look(look: Look, chosen: usize) -> Option<Look> {
    let mut wanted = look;
    match chosen {
        5 => wanted.animate = !look.animate,
        1000..2000 => wanted.opacity = chosen as u32 - 1000,
        2000..3000 => wanted.size = chosen as u32 - 2000,
        3000.. => {
            wanted.color = *PRESETS.get(chosen - 3000)?;
            wanted.accent = None;
            wanted.text = None;
        }
        EDGE_IDS.. if chosen < EDGE_IDS + Edge::ALL.len() => {
            wanted.edge = Edge::ALL[chosen - EDGE_IDS];
        }
        themes::FIRST_ID..themes::SAVE_ID => {
            let (_, theme) = themes::BUILT_IN.get(chosen - themes::FIRST_ID)?;
            wanted = theme.keeping_size(look).apply(look);
        }
        _ => return None,
    }
    Some(wanted)
}

/// Saves the dock's look to a theme file the user can share.
fn save_theme(owner: HWND, look: Look) {
    let Some(path) = themes::save_dialog(owner) else {
        return;
    };
    if let Err(err) = themes::write(&path, Theme::of(look)) {
        themes::tell(owner, &format!("The theme could not be saved: {err}"));
    }
}

/// Wears a theme file the user picks. Only its colour, opacity and size change.
fn load_theme(owner: HWND, look: Look) {
    let Some(path) = themes::open_dialog(owner) else {
        return;
    };
    match themes::read(&path) {
        Ok(theme) => wear(theme.apply(look)),
        Err(text) => themes::tell(owner, &text),
    }
}

fn start_at_signin(on: bool) {
    if let Err(err) = signin::set(on) {
        eprintln!("could not change starting at sign-in: {err}");
    }
}

/// Shows a look on the dock without saving it, while a colour or a slider is
/// being dragged. The size waits until it is let go of.
pub fn preview(look: Look) {
    DOCK.with_borrow_mut(|d| {
        d.look = Look {
            size: d.look.size,
            ..look
        };
        d.draw();
    });
}

/// Saves a new look and applies it.
pub fn wear(look: Look) {
    if let Err(err) = look.save() {
        eprintln!("could not save the dock's look: {err}");
    }
    // Placed for the old edge.
    preview::dismiss(None);
    measure_from(look);
    let (bar, tray_window) = DOCK.with_borrow_mut(|d| {
        d.look = look;
        // Shrunk for the old size.
        d.pictures.clear();
        (d.windows[BAR], d.tray_window)
    });
    // A different height leaves a different space for other windows. Explorer
    // only takes that in directly, so ours steps out of the way.
    tray::lower(tray_window as HWND);
    reserve(bar as HWND, true);
    tray::raise(tray_window as HWND);
    place_strip(DOCK.with_borrow(|d| d.strip) as HWND);
    DOCK.with_borrow_mut(Dock::draw);
}

fn left_click(target: Target) {
    // Anything else opened from the dock takes the place of the tray panel.
    if !matches!(target, Target::Tray | Target::Icon(_)) {
        DOCK.with_borrow_mut(|d| {
            if std::mem::take(&mut d.panel) {
                d.draw();
            }
        });
    }
    match target {
        Target::Start => startmenu::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Search => search(),
        Target::TaskView => taskview::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Network => wifipanel::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Controls => quickpanel::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Clock => calendar::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Bell => noticepanel::toggle(DOCK.with_borrow(|d| d.look)),
        Target::Desktop => show_desktop(),
        Target::Extra(n) => {
            if let Some(path) = DOCK.with_borrow(|d| d.extras.get(n).cloned()) {
                launch(&path);
            }
        }
        Target::Tray => DOCK.with_borrow_mut(|d| {
            d.panel = !d.panel;
            d.opened = (d.panel && d.look.animate).then(Instant::now);
            if d.opened.is_some() {
                d.move_on();
            }
            d.draw();
        }),
        Target::App(n) => {
            let Some((app, front)) = DOCK.with_borrow(|d| Some((d.apps.get(n)?.clone(), d.front)))
            else {
                return;
            };
            preview::dismiss(Some(app.key.clone()));
            let handles: Vec<isize> = app.windows.iter().map(|w| w.0).collect();
            match handles.iter().position(|&h| h == front) {
                // Each click moves on to the program's next window.
                Some(at) if handles.len() > 1 => {
                    apps::switch_to(handles[(at + 1) % handles.len()], front);
                }
                Some(at) => apps::switch_to(handles[at], front),
                None => match handles.first() {
                    Some(&first) => apps::switch_to(first, front),
                    None => {
                        if let Some(link) = &app.link {
                            launch(link);
                            DOCK.with_borrow_mut(|d| {
                                d.hopping.insert(app.key.clone(), Instant::now());
                                d.move_on();
                            });
                        }
                    }
                },
            }
        }
        Target::Blank => show_desktop(),
        Target::Icon(_) => {}
    }
}

fn right_click(owner: HWND, target: Target) {
    // A menu takes the place of whatever the dock has open.
    panel::dismiss_all();
    if matches!(target, Target::Start) {
        return crate::quicklinks::from_start();
    }
    if let Target::Extra(n) = target {
        let look = DOCK.with_borrow(|d| d.look);
        if menu(vec![menu::item(1, "\u{E738}", "Remove from here")], look) == 1 {
            DOCK.with_borrow_mut(|d| {
                if n < d.extras.len() {
                    d.extras.remove(n);
                }
                d.extras_changed();
            });
        }
        return;
    }
    let Target::App(n) = target else {
        return settings_menu(owner);
    };
    let Some(app) = DOCK.with_borrow(|d| d.apps.get(n).cloned()) else {
        return;
    };
    preview::dismiss(Some(app.key.clone()));
    // Pins come first among the apps, so this is its place in both.
    let (pinned, look, icon, front) = DOCK.with_borrow_mut(|d| {
        // The menu has the pointer now.
        d.hover = None;
        d.draw();
        (n < d.pins.len(), d.look, d.app_picture(&app), d.front)
    });
    // The window in front if it is this program's, else its first.
    let snap_target = app
        .windows
        .iter()
        .map(|w| w.0)
        .find(|&h| h == front)
        .or(app.windows.first().map(|w| w.0));
    let mut rows = vec![
        Row::Header {
            title: app.name.clone(),
            icon,
        },
        Row::Rule,
    ];
    if app.link.is_some() {
        rows.push(menu::item(1, "\u{E8A7}", "Open"));
    }
    rows.push(match pinned {
        true => menu::item(3, "\u{E77A}", "Unpin from dock"),
        false => menu::item(3, "\u{E718}", "Pin to dock"),
    });
    rows.push(menu::item(4, "\u{E710}", "Add to the right end"));
    if snap_target.is_some() {
        rows.push(Row::Rule);
        rows.push(snap::row());
    }
    if !app.windows.is_empty() {
        rows.push(Row::Rule);
    }
    for (i, (_, title)) in app.windows.iter().enumerate() {
        rows.push(menu::item(100 + i, "\u{E8BB}", format!("Close  {title}")));
    }
    if app.windows.len() > 1 {
        rows.push(Row::Item {
            id: 2,
            glyph: "\u{E74D}",
            label: "Close all windows".to_owned(),
            switch: None,
            danger: true,
            key: None,
        });
    }
    match menu(rows, look) {
        3 => DOCK.with_borrow_mut(|d| {
            if pinned {
                if n < d.pins.len() {
                    d.pins.remove(n);
                }
            } else {
                // A store app is opened by its identity, others by their program.
                let link = match app.key.contains('!') {
                    true => format!("shell:AppsFolder\\{}", app.key).into(),
                    false => app.exe.clone(),
                };
                let at = d.pins.len();
                pins::insert(&mut d.pins, at, apps::pin(&link, app.name.clone()));
            }
            d.pins_changed();
        }),
        1 => {
            if let Some(link) = &app.link {
                launch(link);
            }
        }
        4 => {
            let item = app
                .link
                .clone()
                .unwrap_or_else(|| match app.key.contains('!') {
                    true => format!("shell:AppsFolder\\{}", app.key).into(),
                    false => app.exe.clone(),
                });
            DOCK.with_borrow_mut(|d| {
                if extras::add(&mut d.extras, item) {
                    d.extras_changed();
                }
            });
        }
        2 => app.windows.iter().for_each(|w| apps::close(w.0)),
        chosen @ 200..300 => {
            if let (Some(layout), Some(target)) = (snap::Layout::from_id(chosen), snap_target) {
                snap::apply(target as HWND, layout);
                apps::switch_to(target, 0);
            }
        }
        chosen @ 100..200 => {
            if let Some(&(window, _)) = app.windows.get(chosen - 100) {
                apps::close(window);
            }
        }
        _ => {}
    }
}

/// Set while the tray icons still have to be asked for.
static ICONS_OWED: AtomicBool = AtomicBool::new(false);

/// The window `Shell_NotifyIcon` sends to.
fn first_tray_window() -> HWND {
    let class = tray::wide("Shell_TrayWnd");
    // SAFETY: a null terminated class name.
    unsafe { FindWindowW(class.as_ptr(), null()) }
}

/// Programs add their tray icons again when told a taskbar has appeared.
fn ask_for_icons() {
    let announce = tray::wide("TaskbarCreated");
    // SAFETY: a null terminated message name.
    unsafe {
        SendNotifyMessageW(
            HWND_BROADCAST,
            RegisterWindowMessageW(announce.as_ptr()),
            0,
            0,
        );
    }
}

/// Ten times a second.
fn tick() {
    // Explorer brings its taskbar back now and then.
    taskbar::keep_hidden();
    // Explorer raises its own tray window now and then; icons go to the first.
    let tray_window = DOCK.with_borrow(|d| d.tray_window);
    tray::raise(tray_window as HWND);
    taskbar::pass_focus_on(tray_window as HWND);
    // Asked once Explorer has settled, or it takes the answers itself.
    if ASK_FOR_ICONS.contains(&DOCK.with_borrow(|d| d.ticks)) {
        ICONS_OWED.store(true, Ordering::Relaxed);
    }
    // While Start is up, and until a window is next clicked, Windows keeps its
    // own tray window above every other. Answers would go there.
    if ICONS_OWED.load(Ordering::Relaxed) && first_tray_window() == tray_window as HWND {
        ICONS_OWED.store(false, Ordering::Relaxed);
        ask_for_icons();
    }
    let peek = DOCK.with_borrow_mut(|d| {
        d.ticks = d.ticks.wrapping_add(1);
        let mut changed = SEEN.with_borrow_mut(|seen| std::mem::take(&mut seen.changed));
        if d.ticks.is_multiple_of(4) {
            SEEN.with_borrow_mut(tray::Seen::prune);
        }
        changed |= d.look_around();
        // A click anywhere but the panel and its button closes the panel.
        if d.panel && clicked_outside(&[d.windows[PANEL], d.windows[PILL_WINDOW]]) {
            d.panel = false;
            changed = true;
        }
        let hidden = covered(&d.windows);
        if hidden != d.hidden {
            d.hidden = hidden;
            let show = if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE };
            for &window in [d.strip].iter().chain(&d.windows[..2]) {
                // SAFETY: our own windows.
                unsafe { ShowWindow(window as HWND, show) };
            }
            changed = true;
        }
        let peek = d.peek(changed);
        if changed {
            d.draw();
        }
        peek
    });
    if let Some(wanted) = peek {
        match wanted {
            Some(request) => preview::show(request),
            None => preview::hide(),
        }
        // The name over the icon gives way to the windows.
        DOCK.with_borrow_mut(Dock::draw);
    }
}

fn clicked_outside(mine: &[isize; 2]) -> bool {
    // SAFETY: reads the buttons and what is under the pointer.
    unsafe {
        let down = GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0
            || GetAsyncKeyState(i32::from(VK_RBUTTON)) < 0;
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        down && !mine.contains(&(WindowFromPoint(at) as isize))
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let which = || DOCK.with_borrow(|d| d.windows.iter().position(|&h| h == window as isize));
    let point = (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    );
    match message {
        WM_TIMER if w == FRAME => DOCK.with_borrow_mut(|d| {
            if !d.step() {
                d.moving = false;
                // SAFETY: the frame timer on our own window.
                unsafe { KillTimer(d.windows[BAR] as HWND, FRAME) };
            }
        }),
        WM_TIMER => tick(),
        WM_TASKS => taskview::toggle(DOCK.with_borrow(|d| d.look)),
        WM_QUICK => quickpanel::toggle(DOCK.with_borrow(|d| d.look)),
        WM_WIFI => wifipanel::toggle(DOCK.with_borrow(|d| d.look)),
        WM_THEMES => themepanel::toggle(DOCK.with_borrow(|d| d.look)),
        WM_NOTICES => noticepanel::toggle(DOCK.with_borrow(|d| d.look)),
        // Rolling the wheel over the dock or pill resizes them.
        WM_MOUSEWHEEL => {
            let up = (w >> 16) as u16 as i16 > 0;
            let mut look = DOCK.with_borrow(|d| d.look);
            let size = if up {
                look.size + 5
            } else {
                look.size.saturating_sub(5)
            };
            let size = size.clamp(SIZES.0, SIZES.1);
            if size != look.size {
                look.size = size;
                wear(look);
            }
        }
        WM_CLOSE => {
            // SAFETY: leaves the message loop on this thread.
            unsafe { PostQuitMessage(0) };
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DROPFILES => dropped(window, w as HDROP),
        WM_LBUTTONUP if DOCK.with_borrow(|d| d.strip == window as isize) => show_desktop(),
        WM_RBUTTONUP if DOCK.with_borrow(|d| d.strip == window as isize) => settings_menu(window),
        // Another program took the mouse in the middle of a drag.
        WM_CAPTURECHANGED => DOCK.with_borrow_mut(|d| {
            if d.drag.take().is_some_and(|drag| drag.moved) {
                d.pins_changed();
            }
        }),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN
        | WM_RBUTTONUP | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let Some(which) = which() else { return 0 };
            let target = DOCK.with_borrow(|d| d.target(which, point.0, point.1));
            // Holding a pinned icon and moving it reorders the pins.
            if which == BAR {
                if let (WM_LBUTTONDOWN, Some(Target::App(n))) = (message, target) {
                    let held = DOCK.with_borrow_mut(|d| {
                        d.drag = (n < d.pins.len()).then_some(Drag {
                            pin: n,
                            from: along(point),
                            moved: false,
                        });
                        d.drag.is_some()
                    });
                    if held {
                        preview::dismiss(None);
                        // SAFETY: our own window, until the button comes up.
                        unsafe { SetCapture(window) };
                    }
                }
                if message == WM_MOUSEMOVE && DOCK.with_borrow_mut(|d| d.drag_to(along(point))) {
                    return 0;
                }
                if message == WM_LBUTTONUP
                    && let Some(drag) = DOCK.with_borrow_mut(|d| d.drag.take())
                {
                    // SAFETY: gives back what was taken above.
                    unsafe { ReleaseCapture() };
                    if drag.moved {
                        DOCK.with_borrow_mut(Dock::pins_changed);
                        return 0;
                    }
                }
            }
            if message == WM_MOUSEMOVE {
                let mut leave = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: window,
                    dwHoverTime: 0,
                };
                // SAFETY: asks for WM_MOUSELEAVE on our own window.
                unsafe { TrackMouseEvent(&mut leave) };
                DOCK.with_borrow_mut(|d| {
                    let hover = target.map(|t| (which, t));
                    let changed = d.hover != hover;
                    d.hover = hover;
                    if which == BAR && d.look.animate {
                        d.pointer = d.place(along(point));
                        d.move_on();
                    }
                    // While moving, the next frame shows it.
                    if changed && (!d.moving || which != BAR) {
                        d.draw();
                    }
                });
            }
            match target {
                Some(Target::Icon(n)) => {
                    if let Some((icon, _)) = tray_icons().into_iter().nth(n) {
                        strip::pass_on(&icon, message);
                    }
                }
                Some(Target::Blank) if which == PANEL && message == WM_LBUTTONUP => {}
                Some(target) if message == WM_LBUTTONUP => left_click(target),
                Some(target) if message == WM_RBUTTONUP => right_click(window, target),
                _ => {}
            }
        }
        WM_MOUSELEAVE => DOCK.with_borrow_mut(|d| {
            if d.hover.take().is_some() {
                if d.level > 0.0 {
                    d.move_on();
                }
                d.draw();
            }
        }),
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

/// Lays the unseen window over the strip the dock reserves. A click there goes
/// to the desktop, as the blank parts of the dock do.
fn place_strip(window: HWND) {
    let area = strip_area(scaled(HEIGHT + GAP * 2));
    // SAFETY: our own window. It stays below the dock's, made topmost after it.
    unsafe {
        // Not quite clear, or clicks would pass through it.
        SetLayeredWindowAttributes(window, 0, 1, LWA_ALPHA);
        SetWindowPos(
            window,
            null_mut(),
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Minimises everything, or brings it back if it already is.
pub fn show_desktop() {
    press(&[VK_LWIN, u16::from(b'D')]);
}

/// Pins what was dropped on the dock, where it was dropped.
fn dropped(window: HWND, drop: HDROP) {
    let mut point = POINT { x: 0, y: 0 };
    let mut paths = Vec::new();
    // SAFETY: the handle is the one Windows sent, given back below.
    unsafe {
        DragQueryPoint(drop, &mut point);
        for n in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0) {
            let mut path = vec![0u16; 1024];
            let len = DragQueryFileW(drop, n, path.as_mut_ptr(), path.len() as u32);
            paths.push(PathBuf::from(String::from_utf16_lossy(
                &path[..len as usize],
            )));
        }
        DragFinish(drop);
    }
    DOCK.with_borrow_mut(|d| {
        if d.windows[PILL_WINDOW] == window as isize {
            for path in paths {
                extras::add(&mut d.extras, path);
            }
            return d.extras_changed();
        }
        let first = d.pin_at(along((point.x, point.y))).min(d.pins.len());
        for (at, path) in (first..).zip(paths) {
            let pin = apps::pin(&path, pins::name_of(&path));
            pins::insert(&mut d.pins, at, pin);
        }
        d.pins_changed();
    });
}

/// Keeps maximised windows above the dock, or gives the space back.
fn reserve(window: HWND, on: bool) {
    // SAFETY: a zeroed structure with its size and window is what these expect.
    unsafe {
        let mut data: APPBARDATA = std::mem::zeroed();
        data.cbSize = size_of::<APPBARDATA>() as u32;
        data.hWnd = window;
        if !on {
            SHAppBarMessage(ABM_REMOVE, &mut data);
            return;
        }
        data.uCallbackMessage = WM_USER + 1;
        SHAppBarMessage(ABM_NEW, &mut data);
        let tall = scaled(HEIGHT + GAP * 2);
        data.uEdge = match edge() {
            Edge::Bottom => ABE_BOTTOM,
            Edge::Top => ABE_TOP,
            Edge::Left => ABE_LEFT,
            Edge::Right => ABE_RIGHT,
        };
        data.rc = strip_area(tall);
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        // Windows may have moved the near side in; the thickness stays ours.
        match edge() {
            Edge::Bottom => data.rc.top = data.rc.bottom - tall,
            Edge::Top => data.rc.bottom = data.rc.top + tall,
            Edge::Left => data.rc.right = data.rc.left + tall,
            Edge::Right => data.rc.left = data.rc.right - tall,
        }
        SHAppBarMessage(ABM_SETPOS, &mut data);
    }
}

/// A window owned by another always stays in front of it.
fn create(title: &str, owner: HWND) -> io::Result<HWND> {
    let (class, title) = (tray::wide(CLASS), tray::wide(title));
    // SAFETY: the class is registered by `run`, and the strings live across the call.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            owner,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

/// Asks a running dock to close. True if there was one.
pub fn quit() -> bool {
    let (class, title) = (tray::wide(CLASS), tray::wide(MAIN));
    // SAFETY: both strings are null terminated.
    unsafe {
        let window = FindWindowW(class.as_ptr(), title.as_ptr());
        !window.is_null() && PostMessageW(window, WM_CLOSE, 0, 0) != 0
    }
}

/// Shows the dock until it is quit, or for `seconds`. The caller hides
/// Explorer's taskbar first and restores it after.
pub fn run(seconds: Option<u64>) -> io::Result<()> {
    // Before anything is shown, so that a look chosen there is the one loaded below.
    if welcome::first_run() {
        return Ok(());
    }
    apps::start();
    crate::paint::start();
    let class = tray::wide(CLASS);
    // SAFETY: the class name is copied on registration, and the procedure matches.
    unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.style = CS_DBLCLKS;
        kind.lpfnWndProc = Some(procedure);
        kind.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        kind.lpszClassName = class.as_ptr();
        if RegisterClassW(&kind) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // Owning the dock's windows keeps the strip behind them: a click on it
    // would otherwise bring it in front, and it would swallow all the rest.
    let strip = create("strip", null_mut())?;
    let windows = [
        create(MAIN, strip)?,
        create("pill", strip)?,
        create("tray", strip)?,
    ];
    let look = Look::load();
    measure_from(look);
    // Kept up to date in case the program has moved.
    start_at_signin(look.signin);
    // Before our tray window exists, so Explorer hears this directly.
    reserve(windows[BAR], true);
    let tray_window = tray::open()?;
    preview::create()?;
    // The first look is taken here, so the dock starts with its apps in place.
    publish(read_desktop());
    // So that Start has its list the first time it is opened.
    startmenu::gather();
    std::thread::spawn(|| {
        apps::start();
        loop {
            std::thread::sleep(LOOK_EVERY);
            publish(read_desktop());
        }
    });
    DOCK.with_borrow_mut(|d| {
        d.windows = windows.map(|w| w as isize);
        d.strip = strip as isize;
        d.tray_window = tray_window as isize;
        d.look = look;
        d.pins = pins::load();
        d.extras = extras::load();
        d.look_around();
        d.draw();
    });
    if blinkseek().is_none() {
        offer_blinkseek();
    }
    // SAFETY: our own windows and timers, and an ordinary message loop.
    unsafe {
        place_strip(strip);
        ShowWindow(strip, SW_SHOWNOACTIVATE);
        DragAcceptFiles(windows[BAR], 1);
        DragAcceptFiles(windows[PILL_WINDOW], 1);
        ShowWindow(windows[BAR], SW_SHOWNOACTIVATE);
        ShowWindow(windows[PILL_WINDOW], SW_SHOWNOACTIVATE);
        SetTimer(windows[BAR], LOOK, 100, None);
        if let Some(seconds) = seconds {
            let millis = u32::try_from(seconds.saturating_mul(1000)).unwrap_or(u32::MAX);
            SetTimer(null_mut(), 0, millis, Some(stop_later));
        }
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            // For the letters typed into Start.
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    preview::destroy();
    tray::lower(tray_window);
    reserve(windows[BAR], false);
    tray::set_anchor(None);
    // SAFETY: the windows made above. Ours must be gone before Explorer's returns.
    unsafe {
        DestroyWindow(tray_window);
        windows.iter().for_each(|&w| {
            DestroyWindow(w);
        });
        DestroyWindow(strip);
    }
    Ok(())
}

unsafe extern "system" fn stop_later(_: HWND, _: u32, _: usize, _: u32) {
    // SAFETY: leaves the message loop on this thread.
    unsafe { PostQuitMessage(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(handle: isize, exe: &str) -> apps::Window {
        apps::Window {
            handle,
            title: format!("window {handle}"),
            id: None,
            exe: exe.into(),
        }
    }

    #[test]
    fn pins_come_first_and_loose_apps_keep_their_places() {
        let pins = [Pin {
            name: "Editor".into(),
            link: "editor.lnk".into(),
            id: None,
            target: "c:\\editor.exe".into(),
        }];
        let first = group(
            &pins,
            &[window(3, "c:\\b.exe"), window(2, "c:\\a.exe")],
            &[],
        );
        let names = |apps: &[App]| apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&first), ["Editor", "b", "a"]);
        assert!(first[0].windows.is_empty());
        // Bringing another program forward must not move anything.
        let then = group(
            &pins,
            &[
                window(2, "c:\\a.exe"),
                window(5, "c:\\editor.exe"),
                window(3, "c:\\b.exe"),
                window(1, "c:\\a.exe"),
            ],
            &first,
        );
        assert_eq!(names(&then), ["Editor", "b", "a"]);
        assert_eq!(then[0].windows.len(), 1);
        assert_eq!(
            then[2].windows.iter().map(|w| w.0).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[test]
    fn finds_a_store_install_by_its_package_folder() {
        assert_eq!(
            store_app("Starmarine06.Blinkseek_abc123").unwrap(),
            Path::new("shell:AppsFolder\\Starmarine06.Blinkseek_abc123!Blinkseek")
        );
        assert!(store_app("Microsoft.WindowsStore_abc123").is_none());
    }

    #[test]
    fn the_narrow_pill_keeps_the_time_and_day() {
        assert_eq!(short_time("10:59 PM"), "10:59");
        assert_eq!(short_date("Tue 29 Dec"), "29 Dec");
        assert_eq!(short_date("29-12-2026"), "29-12");
    }

    #[test]
    fn the_battery_picture_follows_the_level() {
        assert_eq!(battery_symbol(0, false), "\u{E850}");
        assert_eq!(battery_symbol(100, false), "\u{E83F}");
        assert_eq!(battery_symbol(96, true), "\u{EA93}");
    }
}
