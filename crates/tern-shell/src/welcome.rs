//! The welcome window: shown at the first run, when no look has been saved yet,
//! and again from the dock's right-click menu. It picks the dock's look and can
//! give Windows back, using the same restore as the uninstaller.

use std::cell::RefCell;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::dock::{PRESETS, ui};
use crate::look::{CLEAREST, Edge, Look};
use crate::paint::{Area, Canvas};
use crate::{signin, tray};

const CLASS: &str = "TernWelcome";
const WORDS: &str = "Segoe UI";
const WM_MOUSELEAVE: u32 = 0x2A3;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Logical width at 100% scaling.
const WIDTH: i32 = 432;
/// The sizes and how-solid steps offered, in the same units as `Look`.
const SIZE_STEPS: [u32; 6] = [60, 75, 90, 100, 125, 150];
const SOLID_STEPS: [u32; 5] = [100, 85, 70, 55, CLEAREST];

// Ids of everything that can be pressed in this window. Kept within 300-399,
// with the two dock menu items at 300 and 301.
const COLOR_ID: usize = 330;
const SIZE_ID: usize = 340;
const SOLID_ID: usize = 350;
const ANIMATE_ID: usize = 360;
const SIGNIN_ID: usize = 361;
const START_ID: usize = 370;
const GIVE_ID: usize = 371;
const YES_ID: usize = 372;
const KEEP_ID: usize = 373;
const EDGE_ID: usize = 380;

/// Why the window is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// Nothing saved yet: the welcome, starting the dock with what is chosen.
    FirstRun,
    /// Reopened from the dock's menu.
    Reopened,
    /// Opened straight on the question, from the dock's menu.
    GiveBack,
}

/// What the user ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Keep(Look),
    GiveBack,
}

/// Whether the welcome should show at this start: only when no look was ever saved.
pub fn due(look_saved: bool) -> bool {
    !look_saved
}

/// The restore commands, in order. The dock goes first so that the taskbar is
/// back before Win+E and sign-in are put right, as the uninstaller does.
pub fn restore_steps() -> [(&'static str, &'static str); 2] {
    [
        ("tern-shell.exe", "--restore"),
        ("tern.exe", "--restore-explorer"),
    ]
}

/// The change one pressed choice makes to the look. Other ids change nothing.
pub fn apply(look: Look, id: usize) -> Look {
    let mut look = look;
    match id {
        COLOR_ID..SIZE_ID => {
            if let Some(&color) = PRESETS.get(id - COLOR_ID) {
                look.color = color;
                look.accent = None;
                look.text = None;
            }
        }
        SIZE_ID..SOLID_ID => {
            if let Some(&size) = SIZE_STEPS.get(id - SIZE_ID) {
                look.size = size;
            }
        }
        SOLID_ID..ANIMATE_ID => {
            if let Some(&opacity) = SOLID_STEPS.get(id - SOLID_ID) {
                look.opacity = opacity;
            }
        }
        ANIMATE_ID => look.animate = !look.animate,
        SIGNIN_ID => look.signin = !look.signin,
        EDGE_ID.. => {
            if let Some(&edge) = Edge::ALL.get(id - EDGE_ID) {
                look.edge = edge;
            }
        }
        _ => {}
    }
    look
}

/// Shows the welcome at the first run. Returns true when the dock should stop
/// because Windows was given back.
pub fn first_run() -> bool {
    if !due(Look::is_saved()) {
        return false;
    }
    open(Look::default(), Opening::FirstRun) == Outcome::GiveBack
}

/// Shows the window and waits for the user to finish with it.
pub fn open(look: Look, opening: Opening) -> Outcome {
    let Ok(window) = create() else {
        return Outcome::Keep(look);
    };
    PANEL.set(Some(Panel::new(window, look, opening)));
    PANEL.with_borrow_mut(|p| {
        if let Some(p) = p {
            p.refresh();
        }
    });
    // SAFETY: our own window; the loop ends once the panel has an answer.
    unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        let mut message: MSG = std::mem::zeroed();
        while PANEL.with_borrow(|p| p.as_ref().is_some_and(|p| p.done.is_none())) {
            if GetMessageW(&mut message, null_mut(), 0, 0) <= 0 {
                PostQuitMessage(0);
                break;
            }
            DispatchMessageW(&message);
        }
        DestroyWindow(window);
    }
    let outcome = PANEL
        .take()
        .and_then(|p| p.done)
        .unwrap_or(Outcome::Keep(look));
    match outcome {
        Outcome::Keep(kept) => {
            if let Err(err) = kept.save() {
                eprintln!("could not save the dock's look: {err}");
            }
            if let Err(err) = signin::set(kept.signin) {
                eprintln!("could not change starting at sign-in: {err}");
            }
        }
        Outcome::GiveBack => {
            if let Err(err) = give_back() {
                report_failure(&err);
            }
        }
    }
    outcome
}

/// Runs the restore steps. The taskbar is back and the dock is asked to close
/// by the first; nothing here waits for the dock itself.
fn give_back() -> io::Result<()> {
    let folder = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::other("Tern's folder is not known"))?;
    for (program, argument) in restore_steps() {
        let status = Command::new(folder.join(program))
            .arg(argument)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other(format!("{program} {argument} failed")));
        }
    }
    Ok(())
}

fn report_failure(err: &io::Error) {
    let text = tray::wide(&format!(
        "Explorer could not be put back automatically ({err}).\n\n\
         Double-click %LOCALAPPDATA%\\Tern\\restore-explorer.reg to finish."
    ));
    let title = tray::wide("Tern");
    // SAFETY: both strings are null terminated.
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        );
    }
}

/// A piece of the window. Clickable ones carry an id.
enum Part {
    Title(&'static str),
    Line(&'static str),
    Heading(&'static str),
    Preview,
    Chip {
        id: usize,
        text: String,
        color: Option<u32>,
        selected: bool,
    },
    Switch {
        id: usize,
        label: &'static str,
        on: bool,
    },
    Button {
        id: usize,
        text: &'static str,
        style: Style,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Primary,
    Danger,
    Quiet,
    Warn,
}

impl Part {
    fn id(&self) -> Option<usize> {
        match self {
            Part::Chip { id, .. } | Part::Switch { id, .. } | Part::Button { id, .. } => Some(*id),
            _ => None,
        }
    }
}

struct Shape {
    area: Area,
    part: Part,
}

/// Lays the window out top to bottom, in pixels.
struct Flow {
    pad: i32,
    width: i32,
    y: i32,
    shapes: Vec<Shape>,
}

impl Flow {
    /// The next full-width row, which the caller then fills.
    fn take(&mut self, height: i32) -> Area {
        let area = Area {
            x: self.pad,
            y: self.y,
            w: self.width,
            h: height,
        };
        self.y += height;
        area
    }

    fn put(&mut self, area: Area, part: Part) {
        self.shapes.push(Shape { area, part });
    }

    fn line(&mut self, height: i32, part: Part) {
        let area = self.take(height);
        self.put(area, part);
    }

    fn gap(&mut self, px: i32) {
        self.y += px;
    }
}

/// `n` equal cells across `row`, with `gap` between them.
fn cells(row: Area, n: usize, gap: i32) -> Vec<Area> {
    let count = n.max(1) as i32;
    let each = (row.w - gap * (count - 1)) / count;
    (0..count)
        .map(|i| Area {
            x: row.x + i * (each + gap),
            y: row.y,
            w: each,
            h: row.h,
        })
        .collect()
}

fn layout(look: Look, opening: Opening, confirming: bool) -> (Vec<Shape>, i32) {
    let pad = ui(22);
    let mut flow = Flow {
        pad,
        width: ui(WIDTH) - pad * 2,
        y: pad,
        shapes: Vec::new(),
    };
    let title = if confirming {
        "Give Windows back?"
    } else {
        "Welcome to Tern"
    };
    flow.line(ui(30), Part::Title(title));
    if confirming {
        flow.line(
            ui(18),
            Part::Line("Explorer's taskbar comes back, Win+E opens Explorer again,"),
        );
        flow.line(
            ui(18),
            Part::Line("and Tern stops starting at sign-in. You can install it again later."),
        );
        flow.gap(ui(16));
        let row = flow.take(ui(34));
        let halves = cells(row, 2, ui(8));
        flow.put(
            halves[0],
            Part::Button {
                id: YES_ID,
                text: "Yes, give Windows back",
                style: Style::Danger,
            },
        );
        flow.put(
            halves[1],
            Part::Button {
                id: KEEP_ID,
                text: "Keep Tern",
                style: Style::Quiet,
            },
        );
    } else {
        flow.line(ui(18), Part::Line("Pick how the dock looks."));
        flow.line(
            ui(18),
            Part::Line("You can change it any time from the dock's right-click menu."),
        );
        flow.gap(ui(10));
        flow.line(ui(54), Part::Preview);
        flow.gap(ui(12));

        flow.line(ui(16), Part::Heading("Colour"));
        let row = flow.take(ui(26));
        for (n, area) in cells(row, PRESETS.len(), 0).into_iter().enumerate() {
            let color = PRESETS[n];
            flow.put(
                area,
                Part::Chip {
                    id: COLOR_ID + n,
                    text: String::new(),
                    color: Some(color),
                    selected: look.color == color,
                },
            );
        }
        flow.gap(ui(8));

        flow.line(ui(16), Part::Heading("Size"));
        let row = flow.take(ui(26));
        for (n, area) in cells(row, SIZE_STEPS.len(), ui(4)).into_iter().enumerate() {
            let size = SIZE_STEPS[n];
            flow.put(
                area,
                Part::Chip {
                    id: SIZE_ID + n,
                    text: format!("{size}%"),
                    color: None,
                    selected: look.size == size,
                },
            );
        }
        flow.gap(ui(8));

        flow.line(ui(16), Part::Heading("How solid"));
        let row = flow.take(ui(26));
        for (n, area) in cells(row, SOLID_STEPS.len(), ui(4)).into_iter().enumerate() {
            let solid = SOLID_STEPS[n];
            flow.put(
                area,
                Part::Chip {
                    id: SOLID_ID + n,
                    text: format!("{solid}%"),
                    color: None,
                    selected: look.opacity == solid,
                },
            );
        }
        flow.gap(ui(8));

        flow.line(ui(16), Part::Heading("Side of the screen"));
        let row = flow.take(ui(26));
        for (n, area) in cells(row, Edge::ALL.len(), ui(4)).into_iter().enumerate() {
            let edge = Edge::ALL[n];
            flow.put(
                area,
                Part::Chip {
                    id: EDGE_ID + n,
                    text: edge.name().to_owned(),
                    color: None,
                    selected: look.edge == edge,
                },
            );
        }
        flow.gap(ui(8));

        let row = flow.take(ui(26));
        flow.put(
            row,
            Part::Switch {
                id: ANIMATE_ID,
                label: "Animations",
                on: look.animate,
            },
        );
        let row = flow.take(ui(26));
        flow.put(
            row,
            Part::Switch {
                id: SIGNIN_ID,
                label: "Start at sign-in",
                on: look.signin,
            },
        );
        flow.gap(ui(14));

        let row = flow.take(ui(34));
        let halves = cells(row, 2, ui(8));
        let start = match opening {
            Opening::FirstRun => "Start using Tern",
            _ => "Done",
        };
        flow.put(
            halves[0],
            Part::Button {
                id: START_ID,
                text: start,
                style: Style::Primary,
            },
        );
        flow.put(
            halves[1],
            Part::Button {
                id: GIVE_ID,
                text: "Give me Windows back",
                style: Style::Warn,
            },
        );
    }
    let height = flow.y + pad;
    (flow.shapes, height)
}

struct Panel {
    window: HWND,
    look: Look,
    opening: Opening,
    confirming: bool,
    hover: Option<usize>,
    shapes: Vec<Shape>,
    size: (i32, i32),
    /// Set once the user has finished; ends the wait.
    done: Option<Outcome>,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

impl Panel {
    fn new(window: HWND, look: Look, opening: Opening) -> Self {
        Self {
            window,
            look,
            opening,
            confirming: opening == Opening::GiveBack,
            hover: None,
            shapes: Vec::new(),
            size: (0, 0),
            done: None,
        }
    }

    fn direct(&self) -> bool {
        self.opening == Opening::GiveBack
    }

    fn refresh(&mut self) {
        let (shapes, height) = layout(self.look, self.opening, self.confirming);
        self.shapes = shapes;
        self.size = (ui(WIDTH), height);
        self.hover = None;
        self.draw();
    }

    /// Leaves the question for the choices, or closes when it was opened on it.
    fn leave(&mut self) {
        if self.confirming && !self.direct() {
            self.confirming = false;
            self.refresh();
        } else {
            self.done = Some(Outcome::Keep(self.look));
        }
    }

    fn act(&mut self, id: usize) {
        match id {
            START_ID => self.done = Some(Outcome::Keep(self.look)),
            GIVE_ID => {
                self.confirming = true;
                self.refresh();
            }
            YES_ID => self.done = Some(Outcome::GiveBack),
            KEEP_ID => self.leave(),
            _ => {
                let changed = apply(self.look, id);
                if changed != self.look {
                    self.look = changed;
                    self.refresh();
                }
            }
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.shapes
            .iter()
            .find(|s| s.area.holds(x, y))
            .and_then(|s| s.part.id())
    }

    fn draw(&self) {
        let Some(canvas) = self.paint() else {
            return;
        };
        // SAFETY: takes constants.
        let (screen_w, screen_h) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        canvas.show(
            self.window,
            (screen_w - canvas.width) / 2,
            (screen_h - canvas.height) / 2,
        );
    }

    fn paint(&self) -> Option<Canvas> {
        let (width, height) = self.size;
        let canvas = Canvas::new(width, height)?;
        let look = self.look;
        let ink = look.ink(240);
        let whole = Area {
            x: 0,
            y: 0,
            w: width,
            h: height,
        };
        // Nearly solid whatever the dock is, so that the words stay readable.
        canvas.fill(
            whole,
            look.corner(ui(14)),
            look.surface(0) & 0x00FF_FFFF | 0xF6 << 24,
        );
        canvas.outline(whole, ui(14), look.ink(50));
        for shape in &self.shapes {
            let area = shape.area;
            let lit = shape.part.id().is_some() && self.hover == shape.part.id();
            match &shape.part {
                Part::Title(text) => canvas.words(area, text, WORDS, ui(17), ink),
                Part::Line(text) => canvas.words(area, text, WORDS, ui(11), look.ink(170)),
                Part::Heading(text) => canvas.words(area, text, WORDS, ui(11), look.ink(150)),
                Part::Preview => preview(&canvas, area, look),
                Part::Chip {
                    text,
                    color,
                    selected,
                    ..
                } => chip(&canvas, area, look, text, *color, *selected, lit),
                Part::Switch { label, on, .. } => {
                    switch(&canvas, area, look, label, *on, lit);
                }
                Part::Button { text, style, .. } => button(&canvas, area, look, text, *style, lit),
            }
        }
        Some(canvas)
    }
}

/// The dock as it will look: its surface, with a few icons on it.
fn preview(canvas: &Canvas, area: Area, look: Look) {
    canvas.fill(area, look.corner(ui(12)), look.surface(0));
    canvas.outline(area, ui(12), look.ink(55));
    let side = ui(26);
    let gap = ui(12);
    let total = side * 5 + gap * 4;
    let start_x = area.x + (area.w - total) / 2;
    let y = area.y + (area.h - side) / 2;
    for n in 0..5 {
        let icon = Area {
            x: start_x + n * (side + gap),
            y,
            w: side,
            h: side,
        };
        let shade = if n == 0 { 200 } else { 90 };
        canvas.fill(icon, look.corner(ui(7)), look.ink(shade));
    }
}

fn chip(
    canvas: &Canvas,
    area: Area,
    look: Look,
    text: &str,
    color: Option<u32>,
    selected: bool,
    lit: bool,
) {
    if let Some(color) = color {
        let side = ui(if lit { 24 } else { 20 });
        let dot = Area {
            x: area.x + (area.w - side) / 2,
            y: area.y + (area.h - side) / 2,
            w: side,
            h: side,
        };
        canvas.fill(dot, side / 2, 0xFF00_0000 | color);
        let ring = if selected { 0xFF4C_A8F0 } else { look.ink(90) };
        canvas.outline(dot, side / 2, ring);
    } else {
        let pill = Area {
            x: area.x + ui(2),
            y: area.y + ui(2),
            w: area.w - ui(4),
            h: area.h - ui(4),
        };
        let fill = match (selected, lit) {
            (true, _) => 0xFF2F_6FB0,
            (false, true) => look.ink(40),
            (false, false) => look.ink(16),
        };
        canvas.fill(pill, look.corner(ui(7)), fill);
        let color = if selected { 0xFFFF_FFFF } else { look.ink(240) };
        canvas.text(pill, text, WORDS, ui(11), color);
    }
}

fn switch(canvas: &Canvas, area: Area, look: Look, label: &str, on: bool, lit: bool) {
    let text = Area {
        x: area.x + ui(10),
        w: area.w - ui(60),
        ..area
    };
    let ink = look.ink(if lit { 255 } else { 235 });
    canvas.words(text, label, WORDS, ui(13), ink);
    let track = Area {
        x: area.x + area.w - ui(44),
        y: area.y + (area.h - ui(18)) / 2,
        w: ui(34),
        h: ui(18),
    };
    canvas.fill(track, ui(9), if on { 0xFF4C_A8F0 } else { look.ink(60) });
    let knob = Area {
        x: track.x + if on { ui(18) } else { ui(3) },
        y: track.y + ui(3),
        w: ui(12),
        h: ui(12),
    };
    canvas.fill(knob, ui(6), 0xFFFF_FFFF);
}

fn button(canvas: &Canvas, area: Area, look: Look, text: &str, style: Style, lit: bool) {
    let (fill, color) = match style {
        Style::Primary => (0xFF2F_6FB0, 0xFFFF_FFFF),
        Style::Danger => (0xFFC4_2B1C, 0xFFFF_FFFF),
        Style::Quiet => (look.ink(if lit { 40 } else { 20 }), look.ink(235)),
        Style::Warn => (look.ink(if lit { 40 } else { 20 }), 0xFFFF_8A7A),
    };
    canvas.fill(area, look.corner(ui(8)), fill);
    canvas.text(area, text, WORDS, ui(12), color);
}

/// Keys: Escape leaves, and Enter takes the usual choice.
fn key(panel: &mut Panel, pressed: u16) {
    match pressed {
        VK_ESCAPE => panel.leave(),
        VK_RETURN if panel.confirming => panel.leave(),
        VK_RETURN => panel.act(START_ID),
        _ => {}
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    );
    match message {
        WM_MOUSEMOVE => {
            let mut leave = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: asks for WM_MOUSELEAVE on our own window.
            unsafe { TrackMouseEvent(&mut leave) };
            PANEL.with_borrow_mut(|p| {
                if let Some(p) = p {
                    let hover = p.hit(point.0, point.1);
                    if hover != p.hover {
                        p.hover = hover;
                        p.draw();
                    }
                }
            });
        }
        WM_MOUSELEAVE => PANEL.with_borrow_mut(|p| {
            if let Some(p) = p
                && p.hover.take().is_some()
            {
                p.draw();
            }
        }),
        WM_LBUTTONUP => PANEL.with_borrow_mut(|p| {
            if let Some(p) = p
                && let Some(id) = p.hit(point.0, point.1)
            {
                p.act(id);
            }
        }),
        WM_KEYDOWN => PANEL.with_borrow_mut(|p| {
            if let Some(p) = p {
                key(p, w as u16);
            }
        }),
        // Closing from the keyboard or the system menu means leaving, not a
        // window that never answers.
        WM_CLOSE => PANEL.with_borrow_mut(|p| {
            if let Some(p) = p {
                p.leave();
            }
        }),
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

fn create() -> io::Result<HWND> {
    let (class, title) = (tray::wide(CLASS), tray::wide("Welcome to Tern"));
    // SAFETY: registering twice just fails; the strings live across the calls.
    let window = unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.lpfnWndProc = Some(procedure);
        kind.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        kind.lpszClassName = class.as_ptr();
        RegisterClassW(&kind);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::SIZES;

    #[test]
    fn the_welcome_shows_only_before_a_look_is_saved() {
        assert!(due(false));
        assert!(!due(true));
    }

    #[test]
    fn choices_change_only_their_own_setting() {
        let base = Look::default();
        assert_eq!(apply(base, COLOR_ID + 2).color, PRESETS[2]);
        assert_eq!(apply(base, SIZE_ID).size, 60);
        assert_eq!(apply(base, SOLID_ID + 4).opacity, CLEAREST);
        assert!(!apply(base, ANIMATE_ID).animate);
        assert!(!apply(base, SIGNIN_ID).signin);
        // A choice that is not offered leaves the look alone.
        assert_eq!(apply(base, 999), base);
        assert_eq!(apply(base, COLOR_ID + PRESETS.len()), base);
        // Every size and solidity offered is one the dock accepts as it is.
        for &size in &SIZE_STEPS {
            assert!((SIZES.0..=SIZES.1).contains(&size));
        }
        for &solid in &SOLID_STEPS {
            assert!((CLEAREST..=100).contains(&solid));
        }
    }

    #[test]
    fn restore_runs_the_dock_first_then_explorer() {
        assert_eq!(
            restore_steps(),
            [
                ("tern-shell.exe", "--restore"),
                ("tern.exe", "--restore-explorer"),
            ]
        );
    }

    #[test]
    fn every_press_has_its_own_id_in_the_menu_range() {
        for (opening, confirming) in [
            (Opening::FirstRun, false),
            (Opening::Reopened, false),
            (Opening::Reopened, true),
        ] {
            let ids: Vec<usize> = layout(Look::default(), opening, confirming)
                .0
                .iter()
                .filter_map(|s| s.part.id())
                .collect();
            let mut unique = ids.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), ids.len());
            assert!(ids.iter().all(|id| (300..400).contains(id)));
        }
        let question = layout(Look::default(), Opening::Reopened, true).0;
        let asked: Vec<usize> = question.iter().filter_map(|s| s.part.id()).collect();
        assert_eq!(asked, [YES_ID, KEEP_ID]);
    }
}
