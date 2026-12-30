//! Snapping a window to part of its monitor: a half, a quarter, or maximised.
//! The window previews and the dock's right-click menu offer the choice. The
//! rectangle maths is kept apart from the Windows calls so it can be tested.

use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::look::Look;
use crate::menu::{self, Row};
use crate::paint::{Area, Canvas};

/// The menu ids of the layouts start here, clear of the dock's own ids.
const FIRST_ID: usize = 200;
/// The blue of the dock's switches and selections.
pub const ACCENT: u32 = 0xFF4C_A8F0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Maximize,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub const LAYOUTS: [Layout; 9] = [
    Layout::Maximize,
    Layout::Left,
    Layout::Right,
    Layout::Top,
    Layout::Bottom,
    Layout::TopLeft,
    Layout::TopRight,
    Layout::BottomLeft,
    Layout::BottomRight,
];

impl Layout {
    pub fn id(self) -> usize {
        FIRST_ID + LAYOUTS.iter().position(|&l| l == self).unwrap_or(0)
    }

    pub fn from_id(id: usize) -> Option<Layout> {
        LAYOUTS.get(id.checked_sub(FIRST_ID)?).copied()
    }

    /// Left, top, right and bottom edges on a grid of quarters.
    fn cell(self) -> [i32; 4] {
        match self {
            Layout::Maximize => [0, 0, 4, 4],
            Layout::Left => [0, 0, 2, 4],
            Layout::Right => [2, 0, 4, 4],
            Layout::Top => [0, 0, 4, 2],
            Layout::Bottom => [0, 2, 4, 4],
            Layout::TopLeft => [0, 0, 2, 2],
            Layout::TopRight => [2, 0, 4, 2],
            Layout::BottomLeft => [0, 2, 2, 4],
            Layout::BottomRight => [2, 2, 4, 4],
        }
    }
}

/// The invisible resize borders Windows puts round a window, which its
/// window rectangle counts but its visible frame does not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

fn grow(rect: RECT, by: Frame) -> RECT {
    RECT {
        left: rect.left - by.left,
        top: rect.top - by.top,
        right: rect.right + by.right,
        bottom: rect.bottom + by.bottom,
    }
}

fn frame_between(outer: RECT, visible: RECT) -> Frame {
    Frame {
        left: visible.left - outer.left,
        top: visible.top - outer.top,
        right: outer.right - visible.right,
        bottom: outer.bottom - visible.bottom,
    }
}

/// The part of `work` that a layout covers. Each edge is cut from the grid
/// line, so neighbours meet exactly, with no gap and no overlap.
pub fn region(layout: Layout, work: RECT) -> RECT {
    let [l, t, r, b] = layout.cell();
    let across = |start: i32, end: i32, q: i32| start + (end - start) * q / 4;
    RECT {
        left: across(work.left, work.right, l),
        top: across(work.top, work.bottom, t),
        right: across(work.left, work.right, r),
        bottom: across(work.top, work.bottom, b),
    }
}

/// The window rectangle that puts the layout's visible frame on `work`.
pub fn placement(layout: Layout, work: RECT, frame: Frame) -> RECT {
    grow(region(layout, work), frame)
}

fn work_area(window: HWND) -> Option<RECT> {
    // SAFETY: a stale handle gives no monitor info, which is checked below.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork)
    }
}

fn frame_of(window: HWND) -> Frame {
    let mut outer: RECT = unsafe { zeroed() };
    let mut visible: RECT = unsafe { zeroed() };
    // SAFETY: both rectangles are filled by the calls; a failed attribute
    // query means no frame to correct for.
    unsafe {
        GetWindowRect(window, &mut outer);
        let found = DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut visible).cast(),
            size_of::<RECT>() as u32,
        );
        if found != 0 {
            return Frame::default();
        }
    }
    frame_between(outer, visible)
}

/// Moves `window` to `layout` on the monitor it is on. A minimised or
/// maximised window is restored first, so the snap works on it too.
pub fn apply(window: HWND, layout: Layout) {
    // SAFETY: stale handles make these calls fail harmlessly.
    unsafe {
        if layout == Layout::Maximize {
            ShowWindow(window, SW_MAXIMIZE);
            return;
        }
        if IsIconic(window) != 0 || IsZoomed(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
    }
    // Read after the restore, which is what changes the window's rectangle.
    let Some(work) = work_area(window) else {
        return;
    };
    let target = placement(layout, work, frame_of(window));
    // SAFETY: moves our target window; its place in the stack and whether it
    // is active are left alone.
    unsafe {
        SetWindowPos(
            window,
            null_mut(),
            target.left,
            target.top,
            target.right - target.left,
            target.bottom - target.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The row of layouts for the menu, one small screen each.
pub fn row() -> Row {
    Row::Tiles {
        label: "Snap window",
        tiles: LAYOUTS.iter().map(|&l| (l.id(), l)).collect(),
    }
}

/// Asks which layout to use, with the menu above `bottom`. None if it was left.
pub fn pick(look: Look, anchor: (i32, i32)) -> Option<Layout> {
    Layout::from_id(menu::show(vec![row()], look, anchor))
}

/// Draws a small screen with the part that `layout` covers filled in.
pub fn paint(canvas: &Canvas, area: Area, layout: Layout, frame: u32, fill: u32) {
    let pad = (area.w / 6).max(2);
    canvas.outline(area, area.w / 5, frame);
    let inner = Area {
        x: area.x + pad,
        y: area.y + pad,
        w: area.w - pad * 2,
        h: area.h - pad * 2,
    };
    let [l, t, r, b] = layout.cell();
    let x = |q: i32| inner.x + inner.w * q / 4;
    let y = |q: i32| inner.y + inner.h * q / 4;
    // A hairline between neighbours, once there is room for one.
    let gap = i32::from(inner.w >= 16);
    canvas.fill(
        Area {
            x: x(l) + gap,
            y: y(t) + gap,
            w: (x(r) - x(l) - gap * 2).max(1),
            h: (y(b) - y(t) - gap * 2).max(1),
        },
        area.w / 8,
        fill,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The edges as numbers, since the Windows struct compares by no one.
    fn edges(r: RECT) -> (i32, i32, i32, i32) {
        (r.left, r.top, r.right, r.bottom)
    }

    #[test]
    fn halves_and_quarters_meet_with_no_gap_on_odd_sizes() {
        let work = rect(0, 0, 1921, 1041);
        let (left, right) = (region(Layout::Left, work), region(Layout::Right, work));
        assert_eq!(
            (left.left, left.right, right.left, right.right),
            (0, 960, 960, 1921)
        );
        let (top, bottom) = (region(Layout::Top, work), region(Layout::Bottom, work));
        assert_eq!(
            (top.top, top.bottom, bottom.top, bottom.bottom),
            (0, 520, 520, 1041)
        );
        let tl = region(Layout::TopLeft, work);
        let br = region(Layout::BottomRight, work);
        assert_eq!(tl.right, region(Layout::TopRight, work).left);
        assert_eq!(tl.bottom, region(Layout::BottomLeft, work).top);
        assert_eq!((br.right, br.bottom), (1921, 1041));
        assert_eq!(edges(region(Layout::Maximize, work)), edges(work));
    }

    #[test]
    fn a_second_monitor_keeps_its_own_offsets() {
        let work = rect(1920, 30, 3840, 1040);
        assert_eq!(
            edges(region(Layout::Right, work)),
            edges(rect(2880, 30, 3840, 1040))
        );
        assert_eq!(
            edges(region(Layout::BottomLeft, work)),
            edges(rect(1920, 535, 2880, 1040))
        );
    }

    #[test]
    fn invisible_borders_are_added_back_so_the_frames_line_up() {
        let work = rect(0, 0, 1920, 1040);
        let frame = Frame {
            left: 8,
            top: 0,
            right: 8,
            bottom: 8,
        };
        let left = placement(Layout::Left, work, frame);
        let right = placement(Layout::Right, work, frame);
        assert_eq!(edges(left), edges(rect(-8, 0, 968, 1048)));
        assert_eq!(edges(right), edges(rect(952, 0, 1928, 1048)));
        // The visible frame of the placed window is exactly the region.
        assert_eq!(frame_between(left, region(Layout::Left, work)), frame);
    }

    #[test]
    fn ids_round_trip_and_stay_in_the_menu_range() {
        for layout in LAYOUTS {
            assert!((200..300).contains(&layout.id()));
            assert_eq!(Layout::from_id(layout.id()), Some(layout));
        }
        assert_eq!(Layout::from_id(0), None);
        assert_eq!(Layout::from_id(209), None);
        assert_eq!(Layout::from_id(199), None);
    }
}
