//! The pictures of a program's windows, shown when the pointer rests on its
//! icon. Windows draws each one live; we draw the card around it. It is not one
//! of the dock's see-through windows because those can't hold live pictures.

use std::cell::RefCell;
use std::io;
use std::ptr::{null, null_mut};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmQueryThumbnailSourceSize,
    DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use tern_win::apps;

use crate::dock::{lettering, scaled};
use crate::look::Look;
use crate::motion;
use crate::paint::{Area, Canvas, Picture};
use crate::place;
use crate::snap::{self, Layout};
use crate::tray;

const CLASS: &str = "TernDockPreview";
const WM_MOUSELEAVE: u32 = 0x2A3;
const FADE: usize = 1;
/// Tenths of a second the pointer rests on an icon before its windows show.
const REST: u32 = 2;
/// Tenths of a second away before they go, enough to cross the gap to them.
const LINGER: u32 = 3;

// Sizes at 100% scaling.
const WIDE: i32 = 232;
const PICTURE: i32 = 132;
const HEAD: i32 = 30;
const PAD: i32 = 10;

/// What the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Over<'a> {
    /// The icon of a program with windows open.
    Icon(&'a str),
    Preview,
    Elsewhere,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Show(String),
    Hide,
    Keep,
}

/// When to open and close, counted in tenths of a second.
#[derive(Default)]
pub struct Timing {
    shown: Option<String>,
    candidate: Option<String>,
    waited: u32,
    away: u32,
    /// Closed by a click: stays closed until the pointer leaves the icon.
    dismissed: Option<String>,
}

impl Timing {
    pub fn step(&mut self, over: Over) -> Step {
        match over {
            Over::Preview => {
                self.away = 0;
                self.candidate = None;
                Step::Keep
            }
            Over::Icon(key) => {
                self.away = 0;
                if self.dismissed.as_deref() == Some(key) {
                    return Step::Keep;
                }
                self.dismissed = None;
                if self.shown.as_deref() == Some(key) {
                    return Step::Keep;
                }
                if self.candidate.as_deref() != Some(key) {
                    self.candidate = Some(key.to_owned());
                    self.waited = 0;
                }
                self.waited += 1;
                // Once one is open, its neighbours open at once.
                if self.shown.is_none() && self.waited < REST {
                    return Step::Keep;
                }
                self.shown = Some(key.to_owned());
                Step::Show(key.to_owned())
            }
            Over::Elsewhere => {
                self.candidate = None;
                self.dismissed = None;
                if self.shown.is_none() {
                    return Step::Keep;
                }
                self.away += 1;
                if self.away < LINGER {
                    return Step::Keep;
                }
                self.shown = None;
                Step::Hide
            }
        }
    }

    fn dismiss(&mut self, key: Option<String>) {
        self.shown = None;
        self.candidate = None;
        self.dismissed = key;
    }
}

/// Where the cards go in a window no wider than `room`: each card's place, then
/// the window's size.
fn layout(count: usize, room: i32, wide: i32, tall: i32, pad: i32) -> (Vec<Area>, i32, i32) {
    let count = count.max(1) as i32;
    // Many windows get smaller cards instead of running off the screen.
    let w = wide.min((room - pad * (count + 1)) / count).max(1);
    let h = tall * w / wide;
    let cards = (0..count)
        .map(|n| Area {
            x: pad + n * (w + pad),
            y: pad,
            w,
            h,
        })
        .collect();
    (cards, pad + count * (w + pad), h + pad * 2)
}

/// The largest area of the source's shape that sits centred inside `room`.
fn fit(width: i32, height: i32, room: Area) -> Area {
    if width <= 0 || height <= 0 {
        return room;
    }
    let (mut w, mut h) = (room.w, room.w * height / width);
    if h > room.h {
        (w, h) = (room.h * width / height, room.h);
    }
    Area {
        x: room.x + (room.w - w) / 2,
        y: room.y + (room.h - h) / 2,
        w,
        h,
    }
}

/// One program's windows, and where to put them.
pub struct Request {
    pub key: String,
    /// Handle and title.
    pub windows: Vec<(isize, String)>,
    /// Stands in for a minimised window, which has nothing to show.
    pub icon: Option<Picture>,
    /// Level with the program's icon, just clear of the dock.
    pub anchor: (i32, i32),
    pub look: Look,
}

#[derive(Default)]
struct Preview {
    window: isize,
    timing: Timing,
    request: Option<Request>,
    canvas: Option<Canvas>,
    cards: Vec<Area>,
    thumbs: Vec<isize>,
    hover: Option<usize>,
    opened: Option<Instant>,
}

thread_local! {
    static PREVIEW: RefCell<Preview> = RefCell::default();
}

/// The part of a card under the title.
fn picture_area(card: Area) -> Area {
    let head = scaled(HEAD);
    Area {
        x: card.x + scaled(6),
        y: card.y + head,
        w: card.w - scaled(12),
        h: card.h - head - scaled(6),
    }
}

fn close_area(card: Area) -> Area {
    let side = scaled(22);
    Area {
        x: card.x + card.w - side - scaled(4),
        y: card.y + scaled(4),
        w: side,
        h: side,
    }
}

/// The button that opens the snap layouts, just left of the close cross.
fn snap_area(card: Area) -> Area {
    let close = close_area(card);
    Area {
        x: close.x - close.w - scaled(4),
        ..close
    }
}

/// What a click on a card was for.
#[derive(Clone, Copy)]
enum Pick {
    Close,
    Snap,
    Switch,
}

fn paint(preview: &mut Preview) {
    let (Some(request), Some(canvas)) = (&preview.request, &preview.canvas) else {
        return;
    };
    let look = request.look;
    let whole = Area {
        x: 0,
        y: 0,
        w: canvas.width,
        h: canvas.height,
    };
    // Solid: a live picture over a see-through card is hard to read.
    canvas.fill(whole, 0, look.surface(0) | 0xFF00_0000);
    for (n, (&card, (handle, title))) in preview.cards.iter().zip(&request.windows).enumerate() {
        let lit = preview.hover == Some(n);
        if lit {
            canvas.fill(card, look.corner(scaled(10)), look.ink(30));
        }
        // Leaves room for the snap button and the close cross.
        let text = Area {
            x: card.x + scaled(28),
            y: card.y + scaled(4),
            w: card.w - scaled(84),
            h: scaled(22),
        };
        canvas.text(text, title, "Segoe UI", lettering(12), look.ink(240));
        if lit {
            let snapper = snap_area(card);
            canvas.fill(snapper, look.corner(scaled(6)), look.ink(60));
            let inside = Area {
                x: snapper.x + scaled(3),
                y: snapper.y + scaled(3),
                w: snapper.w - scaled(6),
                h: snapper.h - scaled(6),
            };
            snap::paint(canvas, inside, Layout::Left, look.ink(230), snap::ACCENT);
            let cross = close_area(card);
            canvas.fill(cross, scaled(6), 0xFFC4_2B1C);
            canvas.text(
                cross,
                "\u{E8BB}",
                "Segoe Fluent Icons",
                scaled(10),
                0xFFFF_FFFF,
            );
        }
        // SAFETY: a stale handle reads as not minimised.
        let minimised = unsafe { IsIconic(*handle as HWND) } != 0;
        if let (true, Some(icon)) = (minimised, &request.icon) {
            let room = picture_area(card);
            let side = scaled(48).min(room.h);
            canvas.picture(
                icon,
                Area {
                    x: room.x + (room.w - side) / 2,
                    y: room.y + (room.h - side) / 2,
                    w: side,
                    h: side,
                },
            );
        }
    }
}

/// Asks Windows to draw a live picture of each window into its card.
pub fn register(owner: HWND, windows: &[(isize, String)], cards: &[Area]) -> Vec<isize> {
    let mut thumbs = Vec::new();
    for ((handle, _), &card) in windows.iter().zip(cards) {
        // SAFETY: stale handles make these fail; what is registered is given
        // back by `release`.
        unsafe {
            if IsIconic(*handle as HWND) != 0 {
                continue;
            }
            let mut thumb = 0;
            if DwmRegisterThumbnail(owner, *handle as HWND, &mut thumb) < 0 {
                continue;
            }
            thumbs.push(thumb);
            let mut size: SIZE = std::mem::zeroed();
            DwmQueryThumbnailSourceSize(thumb, &mut size);
            let at = fit(size.cx, size.cy, picture_area(card));
            let mut wanted: DWM_THUMBNAIL_PROPERTIES = std::mem::zeroed();
            wanted.dwFlags = DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE;
            wanted.rcDestination = RECT {
                left: at.x,
                top: at.y,
                right: at.x + at.w,
                bottom: at.y + at.h,
            };
            wanted.fVisible = 1;
            DwmUpdateThumbnailProperties(thumb, &wanted);
        }
    }
    thumbs
}

pub fn release(thumbs: Vec<isize>) {
    for thumb in thumbs {
        // SAFETY: each was registered by `register`.
        unsafe { DwmUnregisterThumbnail(thumb) };
    }
}

/// Opens the preview, or brings an open one up to date.
pub fn show(request: Request) {
    let (window, stale, place, fresh) = PREVIEW.with_borrow_mut(|p| {
        let handles = |r: &Request| r.windows.iter().map(|w| w.0).collect::<Vec<_>>();
        let same = p
            .request
            .as_ref()
            .is_some_and(|old| old.key == request.key && handles(old) == handles(&request));
        let fresh = p.request.is_none();
        // SAFETY: takes nothing.
        let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let edge = request.look.edge;
        // Beside an upright dock there is that much less room.
        let taken = if edge.upright() {
            crate::dock::clearance()
        } else {
            0
        };
        let tall = scaled(HEAD + PICTURE);
        let (cards, width, height) = layout(
            request.windows.len(),
            screen.0 - taken - scaled(PAD) * 2,
            scaled(WIDE),
            tall,
            scaled(PAD),
        );
        let (x, y) = place::popup(
            edge,
            screen,
            0,
            scaled(PAD),
            request.anchor,
            (width, height),
        );
        let place = (x, y, width, height);
        p.canvas = Canvas::new(width, height);
        p.cards = cards;
        p.request = Some(request);
        if !same {
            p.hover = None;
        }
        paint(p);
        // A change of title alone keeps the live pictures as they are.
        let stale = (!same).then(|| std::mem::take(&mut p.thumbs));
        (p.window as HWND, stale, place, fresh)
    });
    // Outside the borrow: these can send messages back to our own procedure.
    // SAFETY: our own window; nothing here takes the focus.
    unsafe {
        if fresh {
            let fade = PREVIEW.with_borrow_mut(|p| {
                let fade = p.request.as_ref().is_some_and(|r| r.look.animate);
                p.opened = fade.then(Instant::now);
                fade
            });
            SetLayeredWindowAttributes(window, 0, if fade { 0 } else { 255 }, LWA_ALPHA);
            if fade {
                SetTimer(window, FADE, 15, None);
            }
        }
        SetWindowPos(
            window,
            HWND_TOPMOST,
            place.0,
            place.1,
            place.2,
            place.3,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(window, null(), 0);
    }
    if let Some(stale) = stale {
        release(stale);
        let (windows, cards) = PREVIEW.with_borrow(|p| {
            let windows = p.request.as_ref().map(|r| r.windows.clone());
            (windows.unwrap_or_default(), p.cards.clone())
        });
        let thumbs = register(window, &windows, &cards);
        PREVIEW.with_borrow_mut(|p| p.thumbs = thumbs);
    }
}

pub fn hide() {
    let (window, thumbs) = PREVIEW.with_borrow_mut(|p| {
        p.request = None;
        p.canvas = None;
        p.cards.clear();
        p.hover = None;
        (p.window as HWND, std::mem::take(&mut p.thumbs))
    });
    release(thumbs);
    // SAFETY: our own window.
    unsafe { ShowWindow(window, SW_HIDE) };
}

/// Closes after a click, and stays closed while the pointer is still there.
pub fn dismiss(key: Option<String>) {
    PREVIEW.with_borrow_mut(|p| {
        let key = key.or_else(|| p.timing.shown.clone());
        p.timing.dismiss(key);
    });
    hide();
}

/// The program whose windows are on show.
pub fn shown() -> Option<String> {
    PREVIEW.with_borrow(|p| p.request.as_ref().map(|r| r.key.clone()))
}

pub fn step(over: Over) -> Step {
    PREVIEW.with_borrow_mut(|p| p.timing.step(over))
}

/// Whether the pointer is on the preview.
pub fn under_pointer() -> bool {
    let window = PREVIEW.with_borrow(|p| p.window);
    // SAFETY: reads the pointer and what is under it.
    unsafe {
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        WindowFromPoint(at) as isize == window
    }
}

/// Asks for a layout beside a card, then moves its window there. The preview
/// closes first, and stays closed while the pointer is on the same icon.
fn snap_card(own: HWND, handle: isize, card: Area, look: Look) {
    let mut at: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: fills the rectangle for our own window.
    unsafe { GetWindowRect(own, &mut at) };
    dismiss(None);
    let middle = at.left + card.x + card.w / 2;
    let bottom = at.top + card.y;
    if let Some(layout) = snap::pick(look, (middle, bottom)) {
        snap::apply(handle as HWND, layout);
        apps::switch_to(handle, 0);
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = (
        i32::from(l as u16 as i16),
        i32::from((l >> 16) as u16 as i16),
    );
    let card_at = |p: &Preview| p.cards.iter().position(|c| c.holds(point.0, point.1));
    match message {
        WM_PAINT => {
            // SAFETY: the structure is filled by `BeginPaint` and handed back.
            unsafe {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                PREVIEW.with_borrow(|p| {
                    if let Some(canvas) = &p.canvas {
                        canvas.copy_to(dc);
                    }
                });
                EndPaint(window, &paint);
            }
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let mut leave = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: window,
                dwHoverTime: 0,
            };
            // SAFETY: asks for WM_MOUSELEAVE on our own window.
            unsafe { TrackMouseEvent(&mut leave) };
            let changed = PREVIEW.with_borrow_mut(|p| {
                let at = card_at(p);
                let changed = p.hover != at;
                p.hover = at;
                if changed {
                    paint(p);
                }
                changed
            });
            if changed {
                // SAFETY: our own window.
                unsafe { InvalidateRect(window, null(), 0) };
            }
        }
        WM_MOUSELEAVE => {
            PREVIEW.with_borrow_mut(|p| {
                p.hover = None;
                paint(p);
            });
            // SAFETY: our own window.
            unsafe { InvalidateRect(window, null(), 0) };
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let hit = PREVIEW.with_borrow(|p| {
                let n = card_at(p)?;
                let card = p.cards[n];
                let request = p.request.as_ref()?;
                let handle = request.windows.get(n)?.0;
                let (x, y) = point;
                let pick = if message == WM_MBUTTONUP || close_area(card).holds(x, y) {
                    Pick::Close
                } else if snap_area(card).holds(x, y) {
                    Pick::Snap
                } else {
                    Pick::Switch
                };
                Some((handle, card, request.look, pick))
            });
            match hit {
                // The next look at the windows drops its card.
                Some((handle, _, _, Pick::Close)) => apps::close(handle),
                Some((handle, card, look, Pick::Snap)) => snap_card(window, handle, card, look),
                Some((handle, _, _, Pick::Switch)) => {
                    dismiss(None);
                    // Nothing counts as in front, so this never minimises.
                    apps::switch_to(handle, 0);
                }
                None => {}
            }
        }
        // The same choice as the snap button, from anywhere on the card.
        WM_RBUTTONUP => {
            let hit = PREVIEW.with_borrow(|p| {
                let n = card_at(p)?;
                let request = p.request.as_ref()?;
                Some((request.windows.get(n)?.0, p.cards[n], request.look))
            });
            if let Some((handle, card, look)) = hit {
                snap_card(window, handle, card, look);
            }
        }
        WM_TIMER if w == FADE => {
            let open = PREVIEW.with_borrow(|p| {
                p.opened
                    .map_or(1.0, |at| motion::opening(at.elapsed().as_secs_f32()))
            });
            // SAFETY: our own layered window and its timer.
            unsafe {
                SetLayeredWindowAttributes(window, 0, (open * 255.0) as u8, LWA_ALPHA);
                if open >= 1.0 {
                    KillTimer(window, FADE);
                }
            }
        }
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

/// Makes the window, hidden. Call once on the dock's thread.
pub fn create() -> io::Result<()> {
    let (class, title) = (tray::wide(CLASS), tray::wide("preview"));
    // SAFETY: the class name is copied on registration, the procedure matches,
    // and the strings live across the calls.
    let window = unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.lpfnWndProc = Some(procedure);
        kind.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        kind.lpszClassName = class.as_ptr();
        if RegisterClassW(&kind) == 0 {
            return Err(io::Error::last_os_error());
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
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
    let round = DWMWCP_ROUND;
    // SAFETY: the value's size is passed; older Windows just refuses.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        )
    };
    PREVIEW.with_borrow_mut(|p| p.window = window as isize);
    Ok(())
}

/// Gives back the live pictures and the window.
pub fn destroy() {
    hide();
    let window = PREVIEW.with_borrow(|p| p.window) as HWND;
    // SAFETY: the window made by `create`.
    unsafe { DestroyWindow(window) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_after_a_rest_and_closes_after_a_moment_away() {
        let mut t = Timing::default();
        for _ in 1..REST {
            assert_eq!(t.step(Over::Icon("a")), Step::Keep);
        }
        assert_eq!(t.step(Over::Icon("a")), Step::Show("a".into()));
        assert_eq!(t.step(Over::Icon("a")), Step::Keep);
        // The next icon along doesn't make you wait again.
        assert_eq!(t.step(Over::Icon("b")), Step::Show("b".into()));
        // Crossing the gap to the preview leaves it open.
        assert_eq!(t.step(Over::Elsewhere), Step::Keep);
        assert_eq!(t.step(Over::Preview), Step::Keep);
        for _ in 1..LINGER {
            assert_eq!(t.step(Over::Elsewhere), Step::Keep);
        }
        assert_eq!(t.step(Over::Elsewhere), Step::Hide);
        assert_eq!(t.step(Over::Elsewhere), Step::Keep);
    }

    #[test]
    fn a_click_keeps_it_closed_until_the_pointer_leaves() {
        let mut t = Timing::default();
        t.dismiss(Some("a".into()));
        for _ in 0..REST * 2 {
            assert_eq!(t.step(Over::Icon("a")), Step::Keep);
        }
        t.step(Over::Elsewhere);
        let opened = (0..REST).map(|_| t.step(Over::Icon("a"))).last();
        assert_eq!(opened, Some(Step::Show("a".into())));
    }

    #[test]
    fn cards_shrink_to_fit_and_pictures_keep_their_shape() {
        let (cards, width, height) = layout(3, 2000, 200, 150, 10);
        assert_eq!(
            (cards[2].x, cards[2].w, width, height),
            (430, 200, 640, 170)
        );
        let (cards, width, _) = layout(10, 1000, 200, 150, 10);
        assert!(width <= 1000 && cards[0].w == 89 && cards[0].h == 66);
        let room = Area {
            x: 0,
            y: 0,
            w: 200,
            h: 100,
        };
        assert_eq!(
            fit(1920, 1080, room),
            Area {
                x: 11,
                y: 0,
                w: 177,
                h: 100
            }
        );
        assert_eq!(
            fit(1000, 100, room),
            Area {
                x: 0,
                y: 40,
                w: 200,
                h: 20
            }
        );
    }
}
