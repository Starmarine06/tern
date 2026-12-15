//! The dock: your pinned and open apps in a floating bar at the bottom centre,
//! with a matching pill on the right for tray icons, battery and clock.
//! None of the three windows takes the focus, so the app you were in keeps it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Instant, SystemTime};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::Networking::WinInet::InternetGetConnectedState;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, ReleaseCapture, SendInput,
    SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_LBUTTON, VK_LWIN, VK_RBUTTON,
    VK_TAB,
};
use windows_sys::Win32::UI::Shell::{
    ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, DragAcceptFiles,
    DragFinish, DragQueryFileW, DragQueryPoint, HDROP, SHAppBarMessage, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use tern_win::apps::{self, Pin};

use crate::look::{CLEAREST, Look, SIZES};
use crate::menu::{self, Chip, Row};
use crate::motion;
use crate::paint::{Area, Canvas, Picture};
use crate::tray::{self, SEEN, Update};
use crate::{pins, preview, signin, strip, taskbar};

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
/// Room above the dock for the name of what is under the pointer.
const TIP: i32 = 36;
const PILL: i32 = 42;
/// Room for icons to grow and hop above the dock.
const HEADROOM: i32 = 24;
/// The timer that looks around, and the one that draws frames while moving.
const LOOK: usize = 1;
const FRAME: usize = 2;

const SYMBOLS: &str = "Segoe Fluent Icons";
const WORDS: &str = "Segoe UI";

/// Colours offered in the menu: the standard one first.
const PRESETS: [u32; 5] = [0x22_1E_2E, 0x10_10_14, 0x1E_2A_3A, 0x3A_1E_2E, 0xEC_EA_F2];

/// The buttons before the apps.
const FIXED: [(Target, &str); 3] = [
    (Target::Start, "Start"),
    (Target::Search, "Search"),
    (Target::TaskView, "Task view"),
];

/// The user's chosen size in percent.
static SIZE: AtomicU32 = AtomicU32::new(100);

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
    Controls,
    Clock,
    Icon(usize),
    /// The dock or pill itself.
    Blank,
}

#[derive(Default)]
struct Dock {
    windows: [isize; 3],
    look: Look,
    pins: Vec<Pin>,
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
    /// The middle of the `^` button and the top of the pill, on screen.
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
                let full = tern_win::thumbs::load(&source, SOURCE, true)
                    .map(|i| Picture::from_rgba(i.width, i.height, i.rgba))?;
                // Big enough for the largest it is drawn, so frames stay cheap.
                let side = (scaled(ICON) as f32 * (1.0 + motion::GROW)).ceil() as i32;
                let canvas = Canvas::new(side, side)?;
                let whole = Area {
                    x: 0,
                    y: 0,
                    w: side,
                    h: side,
                };
                canvas.picture(&full, whole);
                Some(canvas.into_picture())
            })
            .clone()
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
        let (cell, icon, pad, height) = (scaled(CELL), scaled(ICON), scaled(PAD), scaled(HEIGHT));
        let tip = scaled(TIP);
        let top = tip + scaled(HEADROOM);
        let count = self.apps.len() + FIXED.len();
        let widths: Vec<i32> = (0..count)
            .map(|n| (cell as f32 * self.grown(n)).round() as i32)
            .collect();
        let width = widths.iter().sum::<i32>() + pad * 2;
        // Room for a long name over the first or last icon, and for growth.
        let spare = scaled(120);
        // The window keeps one size, so the pointer's place in it is steady.
        let Some(canvas) = Canvas::new(count as i32 * cell + pad * 2 + spare * 2, top + height)
        else {
            return;
        };
        let bar = Area {
            x: (canvas.width - width) / 2,
            y: top,
            w: width,
            h: height,
        };
        self.surface(&canvas, bar, scaled(19));
        let mut hits = vec![(bar, Target::Blank)];
        let mut name = None;
        let mut left = bar.x + pad;
        for (n, &wide) in widths.iter().enumerate() {
            let target = FIXED
                .get(n)
                .map_or_else(|| Target::App(n - FIXED.len()), |f| f.0);
            let scale = self.grown(n);
            let size = (icon as f32 * scale).round() as i32;
            // Icons stand on one line and grow upwards from it.
            let floor = bar.y + (height - icon) / 2 - scaled(2) + icon;
            let app = (n >= FIXED.len()).then(|| self.apps[n - FIXED.len()].clone());
            let hop = app
                .as_ref()
                .and_then(|a| self.hopping.get(&a.key))
                .filter(|_| self.look.animate)
                .map_or(0, |since| {
                    (motion::hop(since.elapsed().as_secs_f32()) * icon as f32) as i32
                });
            let picture = Area {
                x: left + (wide - size) / 2,
                y: floor - size - hop,
                w: size,
                h: size,
            };
            let here = Area {
                x: left,
                y: picture.y.min(bar.y),
                w: wide,
                h: bar.y + height - picture.y.min(bar.y),
            };
            left += wide;
            hits.push((here, target));
            let lit = self.lit(BAR, target);
            if lit {
                // Growing shows what is pointed at; without it, a tint does.
                if !self.look.animate {
                    let inner = Area {
                        x: here.x + scaled(2),
                        y: bar.y + scaled(5),
                        w: wide - scaled(4),
                        h: height - scaled(10),
                    };
                    canvas.fill(inner, scaled(10), self.look.ink(28));
                }
                name = FIXED.get(n).map(|f| (picture, f.1.to_owned()));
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
                        let dot = Area {
                            x: here.x + (wide - long) / 2,
                            y: bar.y + height - scaled(7),
                            w: long,
                            h: scaled(4),
                        };
                        let color = if active {
                            0xFF60_CDFF
                        } else {
                            self.look.ink(215)
                        };
                        canvas.fill(dot, scaled(2), color);
                    }
                    // Its windows, when on show, say what it is.
                    if lit && preview::shown().as_ref() != Some(&app.key) {
                        name = Some((picture, app.name));
                    }
                }
            }
        }
        if let Some((over, name)) = name {
            let size = lettering(13);
            let wide = canvas.measure(&name, WORDS, size).min(spare * 2) + scaled(20);
            let tall = tip - scaled(8);
            let area = Area {
                x: (over.x + over.w / 2 - wide / 2).clamp(0, canvas.width - wide),
                y: (over.y.min(bar.y) - tall - scaled(6)).max(0),
                w: wide,
                h: tall,
            };
            canvas.fill(area, scaled(9), self.look.surface(20));
            canvas.outline(area, scaled(9), self.look.ink(55));
            canvas.text(area, &name, WORDS, size, self.look.ink(240));
        }
        self.hits[BAR] = hits;
        let screen = screen();
        canvas.show(
            self.windows[BAR] as HWND,
            screen.left + (screen.right - screen.left - canvas.width) / 2,
            screen.bottom - scaled(GAP) - canvas.height,
        );
    }

    /// Where along the dock a point of its window is, in places.
    fn place(&self, x: i32) -> f32 {
        let count = (self.apps.len() + FIXED.len()) as i32;
        let cell = scaled(CELL);
        // The window is centred on the icons at rest.
        let width = count * cell + scaled(PAD) * 2 + scaled(120) * 2;
        let first = (width - count * cell) / 2;
        (x - first) as f32 / cell as f32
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
    fn pin_at(&self, x: i32) -> usize {
        (self.place(x).floor() as isize - FIXED.len() as isize).max(0) as usize
    }

    /// Saves the pins and shows them.
    fn pins_changed(&mut self) {
        pins::save(&self.pins);
        self.look_around();
        self.draw();
    }

    /// The pointer moving with a pinned icon held. True once it is a drag.
    fn drag_to(&mut self, x: i32) -> bool {
        let Some(mut drag) = self.drag else {
            return false;
        };
        // SAFETY: takes a constant.
        drag.moved |= (x - drag.from).abs() > unsafe { GetSystemMetrics(SM_CXDRAG) }.max(6);
        if drag.moved {
            let to = self.pin_at(x).min(self.pins.len().saturating_sub(1));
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
        let top = screen().bottom - scaled(GAP) - scaled(HEIGHT);
        Some(preview::Request {
            key: app.key.clone(),
            icon: self.app_picture(&app),
            windows: app.windows,
            middle: bar.left + area.x + area.w / 2,
            // Clear of the tallest a grown icon reaches.
            bottom: top - scaled(16),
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
        let edge = scaled(10);
        let width = edge * 2 + step + controls_wide + clock_wide;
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
        let tray = part(edge, step);
        let controls = part(tray.x + tray.w, controls_wide);
        let time = part(controls.x + controls.w, clock_wide);
        for (area, target) in [
            (tray, Target::Tray),
            (controls, Target::Controls),
            (time, Target::Clock),
        ] {
            let open = target == Target::Tray && self.panel;
            if open || self.lit(PILL_WINDOW, target) {
                canvas.fill(area, scaled(10), self.look.ink(28));
            }
        }
        let ink = self.look.ink(240);
        let arrow = if self.panel { "\u{E70D}" } else { "\u{E70E}" };
        canvas.text(tray, arrow, SYMBOLS, scaled(12), ink);
        let at = |n: i32| part(controls.x + scaled(4) + step * n, step);
        let network = if status.online {
            "\u{E701}"
        } else {
            "\u{F384}"
        };
        canvas.text(at(0), network, SYMBOLS, symbol, ink);
        let speaker = match status.volume {
            Some((_, true)) | None => "\u{E74F}",
            Some((0, _)) => "\u{E992}",
            Some((1..=33, _)) => "\u{E993}",
            Some((34..=66, _)) => "\u{E994}",
            Some(_) => "\u{E995}",
        };
        canvas.text(at(1), speaker, SYMBOLS, symbol, ink);
        if let Some((level, charging)) = status.battery {
            canvas.text(at(2), battery_symbol(level, charging), SYMBOLS, symbol, ink);
            let words = part(at(2).x + step - scaled(2), percent_wide + scaled(4));
            canvas.text(words, &percent, WORDS, size, ink);
        }
        canvas.text(time, &clock, WORDS, size, ink);
        self.hits[PILL_WINDOW] = vec![
            (whole, Target::Blank),
            (tray, Target::Tray),
            (controls, Target::Controls),
            (time, Target::Clock),
        ];
        let screen = screen();
        let x = screen.right - scaled(GAP) - width;
        // Level with the middle of the dock.
        let y = screen.bottom - scaled(GAP) - (scaled(HEIGHT) + height) / 2;
        canvas.show(self.windows[PILL_WINDOW] as HWND, x, y);
        self.arrow = (x + tray.x + tray.w / 2, y);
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
                canvas.fill(here, scaled(10), self.look.ink(28));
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
        // Centred over the `^` button, but never off the screen.
        let (middle, top) = self.arrow;
        let furthest = screen.right - scaled(GAP) - canvas.width;
        canvas.show_faded(
            window,
            (middle - canvas.width / 2).min(furthest),
            top - scaled(GAP) - canvas.height + rise,
            (open * 255.0) as u8,
        );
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

    /// Looks again at the windows and the status. True when something changed.
    fn look_around(&mut self) -> bool {
        let front = apps::foreground();
        let mut owner = 0;
        // SAFETY: a stale handle leaves the number at zero.
        unsafe { GetWindowThreadProcessId(front as HWND, &mut owner) };
        let front = if owner == std::process::id() {
            self.front
        } else {
            front
        };
        let open = apps::windows();
        let found = group(&self.pins, &open, &self.apps);
        let status = Self::read_status();
        let changed = front != self.front || found != self.apps || status != self.status;
        (self.front, self.apps, self.status) = (front, found, status);
        changed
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

/// Sends key presses (true) and releases (false), in order.
pub fn send(keys: &[(u16, bool)]) {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(key, down)| {
            // SAFETY: a zeroed input is valid, and the keyboard member is filled in.
            unsafe {
                let mut input: INPUT = std::mem::zeroed();
                input.r#type = INPUT_KEYBOARD;
                input.Anonymous.ki.wVk = key;
                input.Anonymous.ki.dwFlags = if down { 0 } else { KEYEVENTF_KEYUP };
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
    };
}

/// Holds each key in turn, then lets them go.
fn press(keys: &[u16]) {
    let down = keys.iter().map(|&k| (k, true));
    let up = keys.iter().rev().map(|&k| (k, false));
    send(&down.chain(up).collect::<Vec<_>>());
}

fn launch(path: &Path) {
    let path = tray::wide(&path.to_string_lossy());
    let verb = tray::wide("open");
    // SAFETY: both strings are null terminated.
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

/// Blinkseek shows its box when started again. Without it, Windows' search.
pub fn search() {
    match blinkseek() {
        Some(exe) => {
            // It may only take the front if we let it.
            // SAFETY: any process may be named; -1 means whichever asks.
            unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            launch(&exe);
        }
        None => press(&[VK_LWIN, u16::from(b'S')]),
    }
}

/// Shows a menu above the pointer and returns the number of the line chosen.
fn menu(rows: Vec<Row>, look: Look) -> usize {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: fills the point.
    unsafe { GetCursorPos(&mut at) };
    // Clear of the dock itself.
    let above = screen().bottom - scaled(HEIGHT + GAP) - ui(8);
    menu::show(rows, look, at.x, at.y.min(above))
}

fn pick_color(owner: HWND, now: u32) -> Option<u32> {
    // Windows writes colours the other way round.
    let swap = |c: u32| (c & 0x00_FF00) | (c >> 16 & 0xFF) | (c & 0xFF) << 16;
    let mut own = [0x00FF_FFFFu32; 16];
    // SAFETY: the structure and the sixteen custom colours outlive the dialog.
    unsafe {
        let mut choose: CHOOSECOLORW = std::mem::zeroed();
        choose.lStructSize = size_of::<CHOOSECOLORW>() as u32;
        choose.hwndOwner = owner;
        choose.rgbResult = swap(now);
        choose.lpCustColors = own.as_mut_ptr();
        choose.Flags = CC_RGBINIT | CC_FULLOPEN;
        (ChooseColorW(&mut choose) != 0).then(|| swap(choose.rgbResult))
    }
}

/// The menu for the look of the dock and for leaving it.
fn settings_menu(owner: HWND) {
    let look = DOCK.with_borrow(|d| d.look);
    let chip = |id: usize, text: &str, color: Option<u32>, selected: bool| Chip {
        id,
        text: text.to_owned(),
        color,
        selected,
    };
    let mut colors: Vec<Chip> = PRESETS
        .iter()
        .enumerate()
        .map(|(n, &c)| chip(3000 + n, "", Some(c), look.color == c))
        .collect();
    colors.push(chip(1, "+", None, !PRESETS.contains(&look.color)));
    let sizes = [60, 75, 90, 100, 125, 150]
        .map(|p| chip(2000 + p as usize, &p.to_string(), None, look.size == p))
        .into();
    let solid = [100, 85, 70, 55, CLEAREST]
        .map(|p| chip(1000 + p as usize, &format!("{p}%"), None, look.opacity == p))
        .into();
    let switch = |id, glyph, label: &str, on| Row::Item {
        id,
        glyph,
        label: label.to_owned(),
        switch: Some(on),
        danger: false,
    };
    let rows = vec![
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
        Row::Rule,
        switch(5, "\u{E768}", "Animations", look.animate),
        switch(4, "\u{E7E8}", "Start at sign-in", look.signin),
        Row::Rule,
        Row::Item {
            id: 3,
            glyph: "\u{E711}",
            label: "Quit the dock".to_owned(),
            switch: None,
            danger: true,
        },
    ];
    let chosen = menu(rows, look);
    let mut wanted = look;
    match chosen {
        1 => match pick_color(owner, look.color) {
            Some(color) => wanted.color = color,
            None => return,
        },
        5 => wanted.animate = !look.animate,
        4 => {
            wanted.signin = !look.signin;
            start_at_signin(wanted.signin);
        }
        // SAFETY: leaves the message loop on this thread.
        3 => return unsafe { PostQuitMessage(0) },
        1000..2000 => wanted.opacity = chosen as u32 - 1000,
        2000..3000 => wanted.size = chosen as u32 - 2000,
        3000.. => match PRESETS.get(chosen - 3000) {
            Some(&color) => wanted.color = color,
            None => return,
        },
        _ => return,
    }
    wear(wanted);
}

fn start_at_signin(on: bool) {
    if let Err(err) = signin::set(on) {
        eprintln!("could not change starting at sign-in: {err}");
    }
}

/// Saves a new look and applies it.
fn wear(look: Look) {
    if let Err(err) = look.save() {
        eprintln!("could not save the dock's look: {err}");
    }
    SIZE.store(look.size, Ordering::Relaxed);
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
        Target::Start => press(&[VK_LWIN]),
        Target::Search => search(),
        Target::TaskView => press(&[VK_LWIN, VK_TAB]),
        Target::Controls => press(&[VK_LWIN, u16::from(b'A')]),
        Target::Clock => press(&[VK_LWIN, u16::from(b'N')]),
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
    let Target::App(n) = target else {
        return settings_menu(owner);
    };
    let Some(app) = DOCK.with_borrow(|d| d.apps.get(n).cloned()) else {
        return;
    };
    preview::dismiss(Some(app.key.clone()));
    // Pins come first among the apps, so this is its place in both.
    let (pinned, look, icon) = DOCK.with_borrow_mut(|d| {
        // The menu has the pointer now.
        d.hover = None;
        d.draw();
        (n < d.pins.len(), d.look, d.app_picture(&app))
    });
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
        2 => app.windows.iter().for_each(|w| apps::close(w.0)),
        chosen @ 100.. => {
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
            changed |= d.look_around();
        }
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
        WM_DROPFILES => dropped(w as HDROP),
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
                            from: point.0,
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
                if message == WM_MOUSEMOVE && DOCK.with_borrow_mut(|d| d.drag_to(point.0)) {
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
                        d.pointer = d.place(point.0);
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
    let screen = screen();
    let tall = scaled(HEIGHT + GAP * 2);
    // SAFETY: our own window. It stays below the dock's, made topmost after it.
    unsafe {
        // Not quite clear, or clicks would pass through it.
        SetLayeredWindowAttributes(window, 0, 1, LWA_ALPHA);
        SetWindowPos(
            window,
            null_mut(),
            screen.left,
            screen.bottom - tall,
            screen.right - screen.left,
            tall,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Minimises everything, or brings it back if it already is.
fn show_desktop() {
    press(&[VK_LWIN, u16::from(b'D')]);
}

/// Pins what was dropped on the dock, where it was dropped.
fn dropped(drop: HDROP) {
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
        let first = d.pin_at(point.x).min(d.pins.len());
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
        data.uEdge = ABE_BOTTOM;
        data.rc = screen();
        data.rc.top = data.rc.bottom - tall;
        SHAppBarMessage(ABM_QUERYPOS, &mut data);
        data.rc.top = data.rc.bottom - tall;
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
    SIZE.store(look.size, Ordering::Relaxed);
    // Kept up to date in case the program has moved.
    start_at_signin(look.signin);
    // Before our tray window exists, so Explorer hears this directly.
    reserve(windows[BAR], true);
    let tray_window = tray::open()?;
    preview::create()?;
    DOCK.with_borrow_mut(|d| {
        d.windows = windows.map(|w| w as isize);
        d.strip = strip as isize;
        d.tray_window = tray_window as isize;
        d.look = look;
        d.pins = pins::load();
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
        ShowWindow(windows[BAR], SW_SHOWNOACTIVATE);
        ShowWindow(windows[PILL_WINDOW], SW_SHOWNOACTIVATE);
        SetTimer(windows[BAR], LOOK, 100, None);
        if let Some(seconds) = seconds {
            let millis = u32::try_from(seconds.saturating_mul(1000)).unwrap_or(u32::MAX);
            SetTimer(null_mut(), 0, millis, Some(stop_later));
        }
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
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
    fn the_battery_picture_follows_the_level() {
        assert_eq!(battery_symbol(0, false), "\u{E850}");
        assert_eq!(battery_symbol(100, false), "\u{E83F}");
        assert_eq!(battery_symbol(96, true), "\u{EA93}");
    }
}
