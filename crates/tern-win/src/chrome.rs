//! Draws Tern's own content where the title bar was, while Windows keeps doing
//! dragging, resizing, snapping and the shadow.

use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetCursorPos, GetWindowRect, HTCAPTION, HTCLIENT, HTMAXBUTTON, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SW_MAXIMIZE,
    SW_RESTORE, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow,
    WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
};

/// What the window tells us each frame, in client pixels.
#[derive(Default)]
pub struct Areas {
    /// Empty space that drags the window.
    pub caption: Vec<[f32; 4]>,
    pub maximize: [f32; 4],
    /// Set here: the pointer is over the maximise button.
    pub over_maximize: bool,
}

pub type Shared = Arc<Mutex<Areas>>;

struct Hook {
    areas: Shared,
    wake: Box<dyn Fn()>,
}

fn inside(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && x < rect[2] && y >= rect[1] && y < rect[3]
}

/// Height of the invisible resize border.
fn border(window: HWND) -> i32 {
    // SAFETY: metrics for a live window's own scaling.
    unsafe {
        let dpi = GetDpiForWindow(window);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// What is under a client point that Windows would otherwise call content.
fn hit(window: HWND, hook: &Hook, at: POINT) -> Option<u32> {
    let (x, y) = (at.x as f32, at.y as f32);
    // SAFETY: queries about our own window.
    let (zoomed, width) = unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(window, &mut client);
        (IsZoomed(window).as_bool(), client.right)
    };
    let edge = border(window);
    if !zoomed && at.y < edge / 2 + 2 {
        return Some(if at.x < edge {
            HTTOPLEFT
        } else if at.x > width - edge {
            HTTOPRIGHT
        } else {
            HTTOP
        });
    }
    let areas = hook.areas.lock().ok()?;
    if inside(areas.maximize, x, y) {
        Some(HTMAXBUTTON)
    } else if areas.caption.iter().any(|&r| inside(r, x, y)) {
        Some(HTCAPTION)
    } else {
        None
    }
}

fn hover(hook: &Hook, over: bool) {
    if let Ok(mut areas) = hook.areas.lock()
        && areas.over_maximize != over
    {
        areas.over_maximize = over;
        (hook.wake)();
    }
}

unsafe extern "system" fn subclass(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the Hook leaked in `install`, alive for the program.
    let hook = unsafe { &*(data as *const Hook) };
    let on_maximize = wparam.0 == HTMAXBUTTON as usize;
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => {
            // SAFETY: with a true wparam, lparam points at these parameters.
            let sizes = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            let top = sizes.rgrc[0].top;
            // SAFETY: lets Windows work out the side and bottom borders.
            let result = unsafe { DefSubclassProc(window, message, wparam, lparam) };
            // SAFETY: a query about our own window.
            let zoomed = unsafe { IsZoomed(window) }.as_bool();
            // A maximised window hangs over the screen edge by its border.
            sizes.rgrc[0].top = top + if zoomed { border(window) } else { 0 };
            return result;
        }
        WM_NCHITTEST => {
            // SAFETY: the default answer for the borders.
            let usual = unsafe { DefSubclassProc(window, message, wparam, lparam) };
            if usual.0 != HTCLIENT as isize {
                return usual;
            }
            let mut at = POINT {
                x: i32::from(lparam.0 as i16),
                y: i32::from((lparam.0 >> 16) as i16),
            };
            // SAFETY: converts a screen point for our own window.
            let _ = unsafe { ScreenToClient(window, &mut at) };
            return hit(window, hook, at).map_or(usual, |code| LRESULT(code as isize));
        }
        // Reporting the maximise button as such brings up the snap layouts, but
        // then its clicks arrive here rather than in the window.
        WM_NCMOUSEMOVE => hover(hook, on_maximize),
        WM_NCMOUSELEAVE => hover(hook, false),
        WM_NCLBUTTONDOWN if on_maximize => return LRESULT(0),
        WM_NCLBUTTONUP if on_maximize => {
            // SAFETY: maximises or restores our own window.
            unsafe {
                let how = if IsZoomed(window).as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                let _ = ShowWindow(window, how);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: passes the message on exactly as received.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Makes the drawing surface notice the new frame. Removing the title bar alone
/// changes the client area without the toolkit hearing a size change, which left
/// everything drawn shifted up. Call once the window is on screen.
pub fn refresh(window: isize) {
    let window = HWND(window as *mut _);
    // SAFETY: resizes our own window by a pixel and straight back.
    unsafe {
        let mut at = RECT::default();
        if IsZoomed(window).as_bool() || GetWindowRect(window, &mut at).is_err() {
            return;
        }
        for extra in [1, 0] {
            let _ = SetWindowPos(
                window,
                None,
                0,
                0,
                at.right - at.left,
                at.bottom - at.top + extra,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOZORDER,
            );
        }
    }
}

/// Keeps the whole window inside the screen it is on, moving it first and only
/// shrinking it if it is bigger than the screen.
pub fn fit(window: isize) {
    let window = HWND(window as *mut _);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: queries and moves our own window.
    unsafe {
        let mut at = RECT::default();
        let screen = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if IsZoomed(window).as_bool()
            || GetWindowRect(window, &mut at).is_err()
            || !GetMonitorInfoW(screen, &mut info).as_bool()
        {
            return;
        }
        let (x, y, width, height) = fitted(at, info.rcWork);
        if (x, y, width, height) != (at.left, at.top, at.right - at.left, at.bottom - at.top) {
            let _ = SetWindowPos(window, None, x, y, width, height, SWP_NOZORDER);
        }
    }
}

/// Position and size that put `window` inside `screen`. The sides and bottom of a
/// window have an invisible border, which may hang over.
fn fitted(window: RECT, screen: RECT) -> (i32, i32, i32, i32) {
    const HANG: i32 = 8;
    let width = (window.right - window.left).min(screen.right - screen.left + 2 * HANG);
    let height = (window.bottom - window.top).min(screen.bottom - screen.top + HANG);
    let x = window
        .left
        .clamp(screen.left - HANG, screen.right + HANG - width);
    let y = window.top.clamp(screen.top, screen.bottom + HANG - height);
    (x, y, width, height)
}

/// Puts the window's top left corner at a screen position.
pub fn move_to(window: isize, x: i32, y: i32) {
    // SAFETY: moves our own window.
    let _ = unsafe {
        SetWindowPos(
            HWND(window as *mut _),
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER,
        )
    };
}

/// The mouse pointer on the screen.
pub fn pointer() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: fills in the structure passed.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

/// Call once, on the window's own thread.
pub fn install(
    window: isize,
    areas: Shared,
    wake: impl Fn() + 'static,
) -> windows::core::Result<()> {
    let window = HWND(window as *mut _);
    let hook = Box::leak(Box::new(Hook {
        areas,
        wake: Box::new(wake),
    }));
    // SAFETY: the hook lives for the rest of the program; the flags only ask the
    // window to work out its frame again.
    unsafe {
        SetWindowSubclass(window, Some(subclass), 2, std::ptr::from_mut(hook) as usize).ok()?;
        SetWindowPos(
            window,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_hanging_off_the_screen_is_brought_back() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let screen = rect(0, 0, 1920, 1020);
        assert_eq!(
            fitted(rect(100, 160, 1600, 1182), screen),
            (100, 6, 1500, 1022)
        );
        assert_eq!(
            fitted(rect(100, 100, 900, 700), screen),
            (100, 100, 800, 600)
        );
        assert_eq!(
            fitted(rect(-500, -50, 2500, 2000), screen),
            (-8, 0, 1936, 1028)
        );
    }

    #[test]
    fn rectangles_include_their_top_left_edge_only() {
        let r = [10.0, 0.0, 20.0, 8.0];
        assert!(inside(r, 10.0, 0.0));
        assert!(!inside(r, 20.0, 4.0) && !inside(r, 15.0, 8.0));
    }
}
