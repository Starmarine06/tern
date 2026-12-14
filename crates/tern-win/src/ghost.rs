//! The see-through window that follows the pointer while a tab is being torn
//! off, showing where the new window will open. It can leave Tern's own window,
//! which nothing drawn inside it could.

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetCursorPos, HWND_TOPMOST, LWA_ALPHA,
    RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

/// Where the new window's top left corner lands, relative to the pointer.
pub const GRAB: (i32, i32) = (120, 18);

thread_local! {
    static WINDOW: RefCell<Option<isize>> = const { RefCell::new(None) };
    static TITLE: RefCell<String> = const { RefCell::new(String::new()) };
}

fn colour(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

unsafe extern "system" fn paint(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message != WM_PAINT {
        // SAFETY: default handling for our own window.
        return unsafe { DefWindowProcW(window, message, w, l) };
    }
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: painting between BeginPaint and EndPaint; brushes are deleted.
    unsafe {
        let dc = BeginPaint(window, &mut ps);
        let mut all = RECT::default();
        let _ = GetClientRect(window, &mut all);
        let fill = |rect: RECT, r, g, b| {
            let brush = CreateSolidBrush(colour(r, g, b));
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        };
        // An outline, a title strip and the tab itself.
        fill(all, 0x4F, 0xC9, 0xB8);
        let body = RECT {
            left: all.left + 2,
            top: all.top + 2,
            right: all.right - 2,
            bottom: all.bottom - 2,
        };
        fill(body, 0x16, 0x18, 0x1D);
        let tab = RECT {
            left: body.left + 8,
            top: body.top + 8,
            right: body.left + 250,
            bottom: body.top + 44,
        };
        fill(tab, 0x2C, 0x30, 0x3A);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, colour(0xE8, 0xEA, 0xF0));
        let mut text: Vec<u16> = TITLE.with(|t| t.borrow().encode_utf16().collect());
        let mut at = RECT {
            left: tab.left + 14,
            right: tab.right - 10,
            ..tab
        };
        if !text.is_empty() {
            DrawTextW(
                dc,
                &mut text,
                &mut at,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
        let _ = EndPaint(window, &ps);
    }
    LRESULT(0)
}

fn create() -> Option<HWND> {
    let class = w!("TernTabGhost");
    // SAFETY: a constant class name and a matching window procedure. The window
    // never takes focus and lets the mouse through.
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(paint),
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class,
            class,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 185, LWA_ALPHA);
        Some(window)
    }
}

/// Shows the preview at the pointer, or moves it there.
pub fn follow(title: &str, width: i32, height: i32) {
    TITLE.with(|t| {
        if *t.borrow() != title {
            *t.borrow_mut() = title.to_owned();
        }
    });
    let Some(window) = WINDOW.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_none() {
            *w = create().map(|h| h.0 as isize);
        }
        w.map(|h| HWND(h as *mut _))
    }) else {
        return;
    };
    let mut at = POINT::default();
    // SAFETY: moves and repaints our own window.
    unsafe {
        let _ = GetCursorPos(&mut at);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            at.x - GRAB.0,
            at.y - GRAB.1,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(Some(window), None, false);
    }
}

pub fn hide() {
    if let Some(window) = WINDOW.with(|w| *w.borrow()) {
        // SAFETY: our own window.
        let _ = unsafe { ShowWindow(HWND(window as *mut _), SW_HIDE) };
    }
}
