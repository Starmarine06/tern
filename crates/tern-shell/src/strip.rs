//! Prototype: the notification area icons in a row, centred at the bottom of
//! the screen. A click is passed to the program that owns the icon, in the form
//! it asked for.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CS_DBLCLKS, CreateWindowExW, DI_NORMAL, DefWindowProcW,
    DestroyWindow, DrawIconEx, GetCursorPos, GetWindowThreadProcessId, HICON, HWND_TOPMOST,
    IDC_ARROW, LoadCursorW, RegisterClassW, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SendNotifyMessageW, SetWindowPos, SystemParametersInfoW, WM_CONTEXTMENU, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::tray::{self, SEEN, Update};

const CLASS: &str = "TernTrayStrip";
/// Sizes in pixels at 100% scaling.
const CELL: i32 = 40;
const PICTURE: i32 = 20;
/// What programs that ask for the newer behaviour get after a left click.
const NIN_SELECT: u32 = WM_USER;

pub fn sharp_text() {
    // SAFETY: a documented constant; failing only leaves the strip blurry.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn scaled(size: i32) -> i32 {
    // SAFETY: takes nothing.
    size * unsafe { GetDpiForSystem() } as i32 / 96
}

/// The icons to draw, in order, each with our copy of its picture.
pub fn shown() -> Vec<(Update, isize)> {
    SEEN.with_borrow(|seen| {
        seen.icons
            .iter()
            .filter(|(_, icon)| icon.state & 1 == 0)
            .filter_map(|(key, icon)| Some((icon.clone(), *seen.pictures.get(key)?)))
            .collect()
    })
}

/// What a program is told for one mouse message.
fn events(version: u32, mouse: u32) -> Vec<u32> {
    let after = match mouse {
        WM_LBUTTONUP if version >= 3 => Some(NIN_SELECT),
        WM_RBUTTONUP if version >= 3 => Some(WM_CONTEXTMENU),
        _ => None,
    };
    std::iter::once(mouse).chain(after).collect()
}

/// Lays an event out as the two numbers of the callback message.
fn pack(version: u32, id: u32, event: u32, at: (i32, i32)) -> (WPARAM, LPARAM) {
    if version >= 4 {
        let place = (at.0 as u32 & 0xffff) | (at.1 as u32 & 0xffff) << 16;
        let what = (event & 0xffff) | (id & 0xffff) << 16;
        (place as WPARAM, what as i32 as LPARAM)
    } else {
        (id as WPARAM, event as LPARAM)
    }
}

pub fn pass_on(icon: &Update, mouse: u32) {
    if icon.callback == 0 {
        return;
    }
    let window = tray::window_of(icon.window);
    let mut at = POINT { x: 0, y: 0 };
    let mut pid = 0;
    // SAFETY: both point to values that live across the calls.
    unsafe {
        GetCursorPos(&mut at);
        GetWindowThreadProcessId(window, &mut pid);
        // Lets its menu come to the front, and close when you click elsewhere.
        if mouse != WM_MOUSEMOVE {
            AllowSetForegroundWindow(pid);
        }
    }
    for event in events(icon.version, mouse) {
        let (w, l) = pack(icon.version, icon.id, event, (at.x, at.y));
        // SAFETY: two plain numbers, sent without waiting for an answer.
        unsafe { SendNotifyMessageW(window, icon.callback, w, l) };
    }
}

/// Fits the strip to the number of icons and centres it above what is below.
pub fn arrange(window: HWND) {
    let cell = scaled(CELL);
    let width = shown().len().max(1) as i32 * cell;
    let mut area = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: the structure matches the question asked.
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0);
        let left = area.left + (area.right - area.left - width) / 2;
        let show = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(
            window,
            HWND_TOPMOST,
            left,
            area.bottom - cell,
            width,
            cell,
            show,
        );
        InvalidateRect(window, null(), 1);
    }
}

fn paint(window: HWND) {
    let icons = shown();
    let (cell, picture) = (scaled(CELL), scaled(PICTURE));
    // SAFETY: painting our own window between BeginPaint and EndPaint.
    unsafe {
        let mut state: PAINTSTRUCT = std::mem::zeroed();
        let surface = BeginPaint(window, &mut state);
        let brush = CreateSolidBrush(0x0020_2020);
        FillRect(surface, &state.rcPaint, brush);
        DeleteObject(brush);
        for (i, (_, handle)) in icons.iter().enumerate() {
            let edge = (cell - picture) / 2;
            DrawIconEx(
                surface,
                i as i32 * cell + edge,
                edge,
                *handle as HICON,
                picture,
                picture,
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
        EndPaint(window, &state);
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(window),
        // Escape.
        WM_KEYDOWN if w == 0x1b => {
            // SAFETY: destroying our own window from its own thread.
            unsafe { DestroyWindow(window) };
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN
        | WM_RBUTTONUP | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let x = i32::from(l as u16 as i16);
            let under = usize::try_from(x / scaled(CELL)).ok();
            if let Some((icon, _)) = under.and_then(|i| shown().into_iter().nth(i)) {
                if message == WM_LBUTTONUP || message == WM_RBUTTONUP {
                    let side = if message == WM_LBUTTONUP {
                        "left"
                    } else {
                        "right"
                    };
                    println!(
                        "{side} click: {} (version {})",
                        tray::program(icon.window),
                        icon.version
                    );
                }
                pass_on(&icon, message);
            }
        }
        // SAFETY: passed on as received.
        _ => return unsafe { DefWindowProcW(window, message, w, l) },
    }
    0
}

/// Makes the strip. `arrange` shows it.
pub fn open() -> io::Result<HWND> {
    let class = tray::wide(CLASS);
    // SAFETY: the class name is copied on registration, and the procedure matches.
    let window = unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.style = CS_DBLCLKS;
        kind.lpfnWndProc = Some(procedure);
        kind.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        kind.lpszClassName = class.as_ptr();
        if RegisterClassW(&kind) == 0 {
            return Err(io::Error::last_os_error());
        }
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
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
    use std::cell::RefCell;

    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIM_ADD, NIM_DELETE, NIM_SETVERSION, NOTIFYICONDATAW,
        NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW, SendMessageW};

    use super::*;

    const CALLBACK: u32 = WM_USER + 77;

    thread_local! {
        static HEARD: RefCell<Vec<(u32, u32)>> = RefCell::default();
    }

    unsafe extern "system" fn owner(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if message == CALLBACK {
            let event = l as u32;
            HEARD.with_borrow_mut(|heard| heard.push((event & 0xffff, event >> 16)));
        }
        // SAFETY: passed on as received.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    #[test]
    fn describes_clicks_as_each_version_expects() {
        assert_eq!(events(0, WM_RBUTTONUP), [WM_RBUTTONUP]);
        assert_eq!(events(4, WM_RBUTTONUP), [WM_RBUTTONUP, WM_CONTEXTMENU]);
        assert_eq!(events(3, WM_LBUTTONUP), [WM_LBUTTONUP, NIN_SELECT]);
        assert_eq!(pack(0, 5, WM_LBUTTONUP, (10, 20)), (5, 0x202));
        assert_eq!(
            pack(4, 5, WM_LBUTTONUP, (10, 20)),
            (0x0014_000a, 0x0005_0202)
        );
    }

    /// A real icon added through Windows, then clicked on the strip.
    #[test]
    fn a_click_reaches_the_program_that_owns_the_icon() {
        let tray = tray::open().unwrap();
        let strip = open().unwrap();
        let class = tray::wide("TernTrayTestOwner");
        // SAFETY: a hidden window of our own and a filled in icon description.
        unsafe {
            let mut kind: WNDCLASSW = std::mem::zeroed();
            kind.lpfnWndProc = Some(owner);
            kind.lpszClassName = class.as_ptr();
            assert_ne!(RegisterClassW(&kind), 0);
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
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
            let mut icon: NOTIFYICONDATAW = std::mem::zeroed();
            icon.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            icon.hWnd = window;
            icon.uID = 9;
            icon.uFlags = NIF_MESSAGE | NIF_ICON;
            icon.uCallbackMessage = CALLBACK;
            icon.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            // Explorer raises its own tray window now and then.
            tray::raise(tray);
            assert_ne!(Shell_NotifyIconW(NIM_ADD, &icon), 0);
            icon.Anonymous.uVersion = 4;
            assert_ne!(Shell_NotifyIconW(NIM_SETVERSION, &icon), 0);

            let at = shown()
                .iter()
                .position(|(held, _)| held.window == window as usize as u32 && held.id == 9)
                .expect("the icon did not reach our tray window");
            let cell = scaled(CELL);
            let point = (at as i32 * cell + cell / 2) | (cell / 2) << 16;
            SendMessageW(strip, WM_RBUTTONUP, 0, point as LPARAM);
            tray::pump();

            tray::set_anchor(Some(RECT {
                left: 100,
                top: 200,
                right: 130,
                bottom: 240,
            }));
            let mut asked: NOTIFYICONIDENTIFIER = std::mem::zeroed();
            asked.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
            asked.hWnd = window;
            asked.uID = 9;
            let mut place: RECT = std::mem::zeroed();
            assert_eq!(Shell_NotifyIconGetRect(&asked, &mut place), 0);
            assert_eq!(
                (place.left, place.top, place.right, place.bottom),
                (100, 200, 130, 240)
            );
            tray::set_anchor(None);

            Shell_NotifyIconW(NIM_DELETE, &icon);
            assert!(
                !shown()
                    .iter()
                    .any(|(held, _)| held.id == 9 && held.version == 4)
            );
            DestroyWindow(window);
            DestroyWindow(strip);
            DestroyWindow(tray);
        }
        HEARD.with_borrow(|heard| {
            assert_eq!(heard, &[(WM_RBUTTONUP, 9), (WM_CONTEXTMENU, 9)]);
        });
    }
}
