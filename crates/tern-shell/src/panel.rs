//! The window behind the dock's own Start, quick settings and task view: one at
//! a time, rounded and solid, closed by Escape or by looking away. It never
//! runs a loop of its own, so the dock keeps going underneath.

use std::cell::RefCell;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::paint::{Area, Canvas};
use crate::tray;

const CLASS: &str = "TernDockPanel";
/// Something the view was waiting for has arrived: draw again.
pub const WM_REFRESH: u32 = WM_APP + 1;

/// Which screen is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Start,
    Quick,
    Calendar,
    Notices,
    Wifi,
    Tasks,
    Themes,
}

/// What a choice or a key leaves the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    Stay,
    Close,
}

pub trait View {
    fn paint(&mut self, canvas: &Canvas, hover: Option<usize>);
    /// Where each thing that can be pressed is, by number.
    fn hits(&self) -> &[(Area, usize)];
    /// Pressed. `x` is where, for sliders.
    fn choose(&mut self, id: usize, x: i32) -> After;
    /// Whether holding the button down on this keeps choosing it.
    fn slides(&self, _id: usize) -> bool {
        false
    }
    /// As `choose`, for something that cares how far down the press was.
    fn press_at(&mut self, id: usize, x: i32, _y: i32) -> After {
        self.choose(id, x)
    }
    /// The button came up after being held on something that slides.
    fn released(&mut self) {}
    fn key(&mut self, _key: u16) -> After {
        After::Stay
    }
    fn typed(&mut self, _letter: char) {}
    fn wheel(&mut self, _up: bool) {}
    /// The window exists, for anything that has to be attached to it.
    fn opened(&mut self, _window: HWND) {}
    /// Where to move to, when what is shown no longer fits.
    fn wants(&mut self) -> Option<RECT> {
        None
    }
}

struct Open {
    window: isize,
    kind: Kind,
    view: Box<dyn View>,
    canvas: Canvas,
    hover: Option<usize>,
    /// The slider being held.
    held: Option<usize>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Closes whatever is open. True if it was of this kind, so that the button
/// which opened it also shuts it.
pub fn close(kind: Kind) -> bool {
    let open = OPEN.with_borrow(|o| o.as_ref().map(|o| (o.window, o.kind)));
    let Some((window, was)) = open else {
        return false;
    };
    dismiss(window as HWND);
    was == kind
}

/// Closes whatever is open.
pub fn dismiss_all() {
    close(Kind::Start);
}

fn dismiss(window: HWND) {
    // Taken first: destroying sends messages that come back here. Dropped
    // after the window, which anything attached to it needs.
    let open = OPEN.with_borrow_mut(|o| match o {
        Some(open) if open.window == window as isize => o.take(),
        _ => None,
    });
    if open.is_some() {
        // SAFETY: the window made by `show`.
        unsafe {
            ReleaseCapture();
            DestroyWindow(window);
        }
    }
}

/// Opens `view` at this place on the screen, and takes the keyboard.
pub fn show(kind: Kind, view: Box<dyn View>, place: RECT) {
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    let (Some(canvas), window) = (Canvas::new(width, height), create()) else {
        return;
    };
    if window.is_null() {
        return;
    }
    OPEN.set(Some(Open {
        window: window as isize,
        kind,
        view,
        canvas,
        hover: None,
        held: None,
    }));
    with(window, |open| open.view.opened(window));
    redraw(window);
    // SAFETY: our own window.
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            place.left,
            place.top,
            width,
            height,
            SWP_SHOWWINDOW,
        );
    }
    crate::menu::focus(window);
}

fn with<T>(window: HWND, act: impl FnOnce(&mut Open) -> T) -> Option<T> {
    OPEN.with(|o| {
        // Busy means Windows called back during a change: nothing to do.
        let mut open = o.try_borrow_mut().ok()?;
        open.as_mut()
            .filter(|o| o.window == window as isize)
            .map(act)
    })
}

fn redraw(window: HWND) {
    with(window, |open| {
        open.view.paint(&open.canvas, open.hover);
    });
    // SAFETY: our own window.
    unsafe { InvalidateRect(window, null(), 0) };
}

fn resize(window: HWND) {
    let Some(place) = with(window, |open| open.view.wants()).flatten() else {
        return;
    };
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    let Some(canvas) = Canvas::new(width, height) else {
        return;
    };
    with(window, |open| open.canvas = canvas);
    // SAFETY: our own window.
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            place.left,
            place.top,
            width,
            height,
            0,
        )
    };
}

/// Back in front, over anything else that stays on top.
fn raise(window: HWND) {
    let stay = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: our own window; one that has gone is refused.
    unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, stay) };
}

fn settle(window: HWND, after: Option<After>) {
    match after {
        Some(After::Close) => dismiss(window),
        Some(After::Stay) => {
            resize(window);
            redraw(window);
            raise(window);
        }
        None => {}
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    );
    let under = |open: &Open| {
        let hit = open.view.hits().iter().rev().find(|h| h.0.holds(x, y));
        hit.map(|h| h.1)
    };
    match message {
        WM_PAINT => {
            // SAFETY: the structure is filled by `BeginPaint` and handed back.
            unsafe {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                with(window, |open| open.canvas.copy_to(dc));
                EndPaint(window, &paint);
            }
        }
        WM_MOUSEMOVE => {
            if let Some(held) = with(window, |open| open.held).flatten() {
                let after = with(window, |open| open.view.press_at(held, x, y));
                settle(window, after);
            } else {
                let changed = with(window, |open| {
                    let now = under(open);
                    std::mem::replace(&mut open.hover, now) != now
                });
                if changed == Some(true) {
                    redraw(window);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let after = with(window, |open| {
                let id = under(open)?;
                open.view.slides(id).then(|| {
                    open.held = Some(id);
                    open.view.press_at(id, x, y)
                })
            })
            .flatten();
            if after.is_some() {
                // SAFETY: our own window, until the button comes up.
                unsafe { SetCapture(window) };
            }
            settle(window, after);
        }
        WM_LBUTTONUP => {
            if with(window, |open| open.held.take()).flatten().is_some() {
                // SAFETY: gives back what was taken above.
                unsafe { ReleaseCapture() };
                let after = with(window, |open| {
                    open.view.released();
                    After::Stay
                });
                settle(window, after);
            } else {
                let after = with(window, |open| under(open).map(|id| open.view.choose(id, x)));
                settle(window, after.flatten());
            }
        }
        WM_MOUSEWHEEL => {
            let up = (w >> 16) as u16 as i16 > 0;
            let after = with(window, |open| {
                open.view.wheel(up);
                After::Stay
            });
            settle(window, after);
        }
        WM_KEYDOWN => {
            // Escape.
            let after = if w == 0x1B {
                Some(After::Close)
            } else {
                with(window, |open| open.view.key(w as u16))
            };
            settle(window, after);
        }
        WM_CHAR => {
            if let Some(letter) = char::from_u32(w as u32) {
                let after = with(window, |open| {
                    open.view.typed(letter);
                    After::Stay
                });
                settle(window, after);
            }
        }
        WM_REFRESH => redraw(window),
        // Another window was clicked, or Alt+Tab.
        WM_ACTIVATE if w & 0xFFFF == WA_INACTIVE as WPARAM => {
            // SAFETY: closes itself once this message is done with.
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        }
        WM_CLOSE => dismiss(window),
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

fn create() -> HWND {
    let (class, title) = (tray::wide(CLASS), tray::wide("panel"));
    // SAFETY: registering twice just fails; the strings live across the calls,
    // and the attribute's size is passed.
    unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.lpfnWndProc = Some(procedure);
        kind.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        kind.lpszClassName = class.as_ptr();
        RegisterClassW(&kind);
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
        );
        // Square if the user likes corners square.
        let round = match crate::look::Look::load().round {
            0 => DWMWCP_DONOTROUND,
            1..60 => DWMWCP_ROUNDSMALL,
            _ => DWMWCP_ROUND,
        };
        DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
        window
    }
}
