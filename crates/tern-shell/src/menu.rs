//! The dock's right-click menu, drawn like the dock: rounded, in the chosen
//! colour, with switches and one-click rows instead of submenus.

use std::cell::RefCell;
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::dock::ui;
use crate::look::Look;
use crate::paint::{Area, Canvas, Picture};
use crate::place;
use crate::snap::{self, Layout};
use crate::tray;

const CLASS: &str = "TernDockMenu";
const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";

// Sizes at 100% scaling. The menu doesn't shrink with the dock.
const WIDE: i32 = 270;
const ROW: i32 = 30;
const HEAD: i32 = 40;
const RULE: i32 = 9;
const GROUP: i32 = 56;
const TILES: i32 = 52;
const PAD: i32 = 6;

/// One choice in a row of them.
#[derive(Clone)]
pub struct Chip {
    pub id: usize,
    pub text: String,
    /// A swatch of this colour instead of the text.
    pub color: Option<u32>,
    pub selected: bool,
}

pub enum Row {
    Header {
        title: String,
        icon: Option<Picture>,
    },
    Item {
        id: usize,
        glyph: &'static str,
        label: String,
        /// Draws a switch, on or off.
        switch: Option<bool>,
        /// Red when pointed at.
        danger: bool,
        /// The letter that chooses it from the keyboard, in capitals.
        key: Option<char>,
    },
    Choices {
        label: &'static str,
        chips: Vec<Chip>,
    },
    /// A row of small screens, one per snap layout, each chosen by its id.
    Tiles {
        label: &'static str,
        tiles: Vec<(usize, Layout)>,
    },
    Rule,
}

/// A plain line of the menu.
pub fn item(id: usize, glyph: &'static str, label: impl Into<String>) -> Row {
    Row::Item {
        id,
        glyph,
        label: label.into(),
        switch: None,
        danger: false,
        key: None,
    }
}

/// A line that is also chosen by `key`. The letter is underlined in the label when
/// the label has it, and shown at the right when it does not.
pub fn keyed(id: usize, glyph: &'static str, label: impl Into<String>, key: char) -> Row {
    Row::Item {
        id,
        glyph,
        label: label.into(),
        switch: None,
        danger: false,
        key: Some(key.to_ascii_uppercase()),
    }
}

impl Row {
    fn height(&self) -> i32 {
        ui(match self {
            Row::Header { .. } => HEAD,
            Row::Item { .. } => ROW,
            Row::Choices { .. } => GROUP,
            Row::Tiles { .. } => TILES,
            Row::Rule => RULE,
        })
    }
}

/// Where everything that can be chosen is, by the number it stands for.
fn layout(rows: &[Row], width: i32) -> (Vec<(Area, usize)>, Vec<Area>, i32) {
    let pad = ui(PAD);
    let mut top = pad;
    let mut hits = Vec::new();
    let mut places = Vec::new();
    for row in rows {
        let area = Area {
            x: pad,
            y: top,
            w: width - pad * 2,
            h: row.height(),
        };
        match row {
            Row::Item { id, .. } => hits.push((area, *id)),
            Row::Choices { chips, .. } => {
                let inner = area.w - ui(16);
                let each = inner / chips.len().max(1) as i32;
                for (n, chip) in chips.iter().enumerate() {
                    let at = Area {
                        x: area.x + ui(8) + each * n as i32,
                        y: area.y + ui(23),
                        w: each,
                        h: ui(28),
                    };
                    hits.push((at, chip.id));
                }
            }
            Row::Tiles { tiles, .. } => {
                let inner = area.w - ui(16);
                let each = inner / tiles.len().max(1) as i32;
                for (n, (id, _)) in tiles.iter().enumerate() {
                    let at = Area {
                        x: area.x + ui(8) + each * n as i32,
                        y: area.y + ui(23),
                        w: each,
                        h: ui(28),
                    };
                    hits.push((at, *id));
                }
            }
            Row::Header { .. } | Row::Rule => {}
        }
        places.push(area);
        top += area.h;
    }
    (hits, places, top + pad)
}

struct Menu {
    rows: Vec<Row>,
    hits: Vec<(Area, usize)>,
    places: Vec<Area>,
    size: (i32, i32),
    at: (i32, i32),
    look: Look,
    hover: Option<usize>,
    /// Set once something is chosen or the menu is left.
    chosen: Option<usize>,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

/// The number after or before `from` among the choices, going round.
fn step(ids: &[usize], from: Option<usize>, down: bool) -> Option<usize> {
    let count = ids.len();
    let at = from.and_then(|id| ids.iter().position(|&i| i == id));
    let next = match (at, down) {
        (Some(n), true) => (n + 1) % count.max(1),
        (Some(n), false) => (n + count - 1) % count.max(1),
        (None, true) => 0,
        (None, false) => count.saturating_sub(1),
    };
    ids.get(next).copied()
}

fn draw(menu: &Menu, window: HWND) {
    if let Some(canvas) = paint(menu) {
        canvas.show(window, menu.at.0, menu.at.1);
    }
}

fn paint(menu: &Menu) -> Option<Canvas> {
    let canvas = Canvas::new(menu.size.0, menu.size.1)?;
    let look = menu.look;
    let ink = look.ink(240);
    let whole = Area {
        x: 0,
        y: 0,
        w: menu.size.0,
        h: menu.size.1,
    };
    // Nearly solid whatever the dock is, so that words stay readable.
    canvas.fill(
        whole,
        look.corner(ui(12)),
        look.surface(0) & 0x00FF_FFFF | 0xF6 << 24,
    );
    canvas.outline(whole, ui(12), look.ink(50));
    for (row, &area) in menu.rows.iter().zip(&menu.places) {
        match row {
            Row::Rule => {
                let line = Area {
                    x: area.x + ui(8),
                    y: area.y + area.h / 2,
                    w: area.w - ui(16),
                    h: 1,
                };
                canvas.fill(line, 0, look.ink(40));
            }
            Row::Header { title, icon } => {
                let mut left = area.x + ui(10);
                if let Some(icon) = icon {
                    let side = ui(22);
                    canvas.picture(
                        icon,
                        Area {
                            x: left,
                            y: area.y + (area.h - side) / 2,
                            w: side,
                            h: side,
                        },
                    );
                    left += side + ui(10);
                }
                let text = Area {
                    x: left,
                    w: area.x + area.w - left - ui(8),
                    ..area
                };
                canvas.words(text, title, WORDS, ui(14), ink);
            }
            Row::Item {
                id,
                glyph,
                label,
                switch,
                danger,
                key,
            } => {
                let key = *key;
                let lit = menu.hover == Some(*id);
                if lit {
                    let fill = if *danger { 0xFFC4_2B1C } else { look.ink(30) };
                    canvas.fill(area, look.corner(ui(8)), fill);
                }
                let color = if lit && *danger { 0xFFFF_FFFF } else { ink };
                let symbol = Area {
                    x: area.x + ui(6),
                    w: ui(24),
                    ..area
                };
                canvas.text(symbol, glyph, SYMBOLS, ui(15), color);
                let room = if switch.is_some() {
                    ui(48)
                } else if key.is_some() {
                    ui(34)
                } else {
                    ui(8)
                };
                let text = Area {
                    x: area.x + ui(40),
                    w: area.w - ui(40) - room,
                    ..area
                };
                canvas.words(text, label, WORDS, ui(13), color);
                // The letter that chooses the row, drawn as a key.
                if let Some(key) = key {
                    let cap = Area {
                        x: area.x + area.w - ui(28),
                        y: area.y + (area.h - ui(18)) / 2,
                        w: ui(20),
                        h: ui(18),
                    };
                    canvas.fill(cap, ui(5), look.ink(if lit { 40 } else { 20 }));
                    canvas.text(cap, &key.to_string(), WORDS, ui(11), look.ink(190));
                }
                if let Some(on) = *switch {
                    let track = Area {
                        x: area.x + area.w - ui(42),
                        y: area.y + (area.h - ui(18)) / 2,
                        w: ui(34),
                        h: ui(18),
                    };
                    canvas.fill(track, ui(9), if on { look.accent() } else { look.ink(60) });
                    let knob = Area {
                        x: track.x + if on { ui(18) } else { ui(3) },
                        y: track.y + ui(3),
                        w: ui(12),
                        h: ui(12),
                    };
                    canvas.fill(knob, ui(6), 0xFFFF_FFFF);
                }
            }
            Row::Tiles { label, tiles } => {
                let title = Area {
                    x: area.x + ui(10),
                    y: area.y + ui(3),
                    w: area.w - ui(20),
                    h: ui(18),
                };
                canvas.words(title, label, WORDS, ui(11), look.ink(160));
                for &(id, layout) in tiles {
                    let Some(&(at, _)) = menu.hits.iter().find(|h| h.1 == id) else {
                        continue;
                    };
                    let lit = menu.hover == Some(id);
                    if lit {
                        canvas.fill(at, look.corner(ui(7)), look.ink(40));
                    }
                    let side = ui(22);
                    let icon = Area {
                        x: at.x + (at.w - side) / 2,
                        y: at.y + (at.h - side) / 2,
                        w: side,
                        h: side,
                    };
                    let frame = look.ink(if lit { 240 } else { 150 });
                    snap::paint(&canvas, icon, layout, frame, snap::ACCENT);
                }
            }
            Row::Choices { label, chips } => {
                let title = Area {
                    x: area.x + ui(10),
                    y: area.y + ui(3),
                    w: area.w - ui(20),
                    h: ui(18),
                };
                canvas.words(title, label, WORDS, ui(11), look.ink(160));
                for chip in chips {
                    let Some(&(at, _)) = menu.hits.iter().find(|h| h.1 == chip.id) else {
                        continue;
                    };
                    let lit = menu.hover == Some(chip.id);
                    if let Some(color) = chip.color {
                        let side = ui(if lit { 24 } else { 20 });
                        let dot = Area {
                            x: at.x + (at.w - side) / 2,
                            y: at.y + (at.h - side) / 2,
                            w: side,
                            h: side,
                        };
                        canvas.fill(dot, side / 2, 0xFF00_0000 | color);
                        let ring = if chip.selected {
                            look.accent()
                        } else {
                            look.ink(90)
                        };
                        canvas.outline(dot, side / 2, ring);
                    } else {
                        let pill = Area {
                            x: at.x + ui(2),
                            y: at.y + ui(2),
                            w: at.w - ui(4),
                            h: at.h - ui(4),
                        };
                        let fill = match (chip.selected, lit) {
                            (true, _) => look.accent(),
                            (false, true) => look.ink(40),
                            (false, false) => look.ink(16),
                        };
                        canvas.fill(pill, look.corner(ui(7)), fill);
                        let color = if chip.selected { look.on_accent() } else { ink };
                        canvas.text(pill, &chip.text, WORDS, ui(11), color);
                    }
                }
            }
        }
    }
    Some(canvas)
}

/// Opens the menu from `anchor`, away from the dock's edge, and waits for a
/// choice. Returns its number, or 0 if the menu was left.
pub fn show(rows: Vec<Row>, look: Look, anchor: (i32, i32)) -> usize {
    let Ok(window) = create() else {
        return 0;
    };
    let width = ui(WIDE);
    let (hits, places, height) = layout(&rows, width);
    // SAFETY: takes constants.
    let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let at = place::popup(
        crate::dock::edge(),
        screen,
        crate::dock::clearance(),
        ui(8),
        anchor,
        (width, height),
    );
    MENU.set(Some(Menu {
        rows,
        hits,
        places,
        size: (width, height),
        at,
        look,
        hover: None,
        chosen: None,
    }));
    MENU.with_borrow(|m| m.iter().for_each(|m| draw(m, window)));
    // SAFETY: our own window; the loop ends once it has an answer.
    unsafe {
        let before = GetForegroundWindow();
        ShowWindow(window, SW_SHOW);
        focus(window);
        // So that a click anywhere else comes here and closes the menu.
        SetCapture(window);
        let mut message: MSG = std::mem::zeroed();
        while MENU.with_borrow(|m| m.as_ref().is_some_and(|m| m.chosen.is_none())) {
            if GetMessageW(&mut message, null_mut(), 0, 0) <= 0 {
                // The dock is closing: pass that on to its own loop.
                PostQuitMessage(0);
                break;
            }
            DispatchMessageW(&message);
        }
        let chosen = MENU.take().and_then(|m| m.chosen).unwrap_or(0);
        ReleaseCapture();
        // Hand the keyboard back, unless another program has taken it.
        if GetForegroundWindow() == window {
            SetForegroundWindow(before);
        }
        DestroyWindow(window);
        chosen
    }
}

/// Takes the keyboard. Opened by Win+X, the dock is in the background, and
/// Windows refuses it a plain `SetForegroundWindow`: the menu would show while
/// keys still went to the program underneath.
pub fn focus(window: HWND) {
    // SAFETY: our own window; the input queues are only joined for this call.
    unsafe {
        // An empty key makes us the program that last had input.
        crate::dock::send(&[(0xE8, true), (0xE8, false)]);
        SetForegroundWindow(window);
        let front = GetForegroundWindow();
        if front != window {
            let theirs = GetWindowThreadProcessId(front, null_mut());
            let ours = GetCurrentThreadId();
            if theirs != 0 && AttachThreadInput(ours, theirs, 1) != 0 {
                SetForegroundWindow(window);
                AttachThreadInput(ours, theirs, 0);
            }
        }
        SetFocus(window);
    }
}

/// The row that a letter key chooses, if any.
fn accelerator(rows: &[Row], key: u16) -> Option<usize> {
    rows.iter().find_map(|row| match row {
        Row::Item {
            id, key: Some(k), ..
        } if *k as u16 == key => Some(*id),
        _ => None,
    })
}

/// Records an answer, which ends the wait.
fn choose(id: usize) {
    MENU.with_borrow_mut(|m| {
        if let Some(menu) = m {
            menu.chosen.get_or_insert(id);
        }
    });
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    );
    let under = || {
        MENU.with_borrow(|m| {
            let menu = m.as_ref()?;
            let hit = menu.hits.iter().find(|h| h.0.holds(point.0, point.1));
            Some(hit.map(|h| h.1))
        })
        .flatten()
    };
    let inside = || {
        MENU.with_borrow(|m| {
            m.as_ref().is_some_and(|m| {
                point.0 >= 0 && point.1 >= 0 && point.0 < m.size.0 && point.1 < m.size.1
            })
        })
    };
    let hover = |to: Option<usize>| {
        MENU.with_borrow_mut(|m| {
            if let Some(menu) = m
                && menu.hover != to
            {
                menu.hover = to;
                draw(menu, window);
            }
        });
    };
    match message {
        WM_MOUSEMOVE => hover(under()),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            if !inside() {
                choose(0);
            }
        }
        WM_LBUTTONUP => {
            if let Some(id) = under() {
                choose(id);
            }
        }
        WM_KEYDOWN => match w as u16 {
            VK_ESCAPE => choose(0),
            VK_RETURN => {
                if let Some(id) = MENU.with_borrow(|m| m.as_ref().and_then(|m| m.hover)) {
                    choose(id);
                }
            }
            key @ (VK_UP | VK_DOWN) => {
                let next = MENU.with_borrow(|m| {
                    let menu = m.as_ref()?;
                    let ids: Vec<usize> = menu.hits.iter().map(|h| h.1).collect();
                    step(&ids, menu.hover, key == VK_DOWN)
                });
                hover(next);
            }
            _ => {
                let found =
                    MENU.with_borrow(|m| m.as_ref().and_then(|m| accelerator(&m.rows, w as u16)));
                if let Some(id) = found {
                    choose(id);
                }
            }
        },
        // Alt+Tab, or another program taking over.
        WM_KILLFOCUS => choose(0),
        WM_CAPTURECHANGED if l as HWND != window => choose(0),
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

fn create() -> io::Result<HWND> {
    let (class, title) = (tray::wide(CLASS), tray::wide("menu"));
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
            null(),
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

    #[test]
    fn rows_stack_and_only_choices_can_be_picked() {
        let chip = |id| Chip {
            id,
            text: String::new(),
            color: None,
            selected: false,
        };
        let rows = [
            Row::Header {
                title: "Dock".into(),
                icon: None,
            },
            Row::Choices {
                label: "Size",
                chips: vec![chip(1), chip(2)],
            },
            Row::Rule,
            item(3, "", "Quit"),
        ];
        let (hits, places, height) = layout(&rows, 300);
        assert_eq!(hits.iter().map(|h| h.1).collect::<Vec<_>>(), [1, 2, 3]);
        for pair in places.windows(2) {
            assert_eq!(pair[0].y + pair[0].h, pair[1].y);
        }
        assert!(height > places[3].y + places[3].h);
        // The two chips sit side by side inside their row.
        assert!(hits[0].0.x + hits[0].0.w <= hits[1].0.x);
    }

    #[test]
    fn arrows_go_round_the_choices() {
        let ids = [4, 5, 6];
        assert_eq!(step(&ids, None, true), Some(4));
        assert_eq!(step(&ids, None, false), Some(6));
        assert_eq!(step(&ids, Some(6), true), Some(4));
        assert_eq!(step(&ids, Some(4), false), Some(6));
        assert_eq!(step(&[], None, true), None);
    }
}
