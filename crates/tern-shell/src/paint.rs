//! Drawing see-through windows: a picture with transparency, made with GDI+ and
//! handed to Windows whole.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, SRCCOPY, SelectObject,
};
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DrawIconEx, GetIconInfo, HICON, ICONINFO, ULW_ALPHA, UpdateLayeredWindow,
};

use crate::tray::wide;

/// Premultiplied, one `0xAARRGGBB` number per pixel.
const FORMAT: i32 = 0x000E_200B;

/// Call once before drawing anything.
pub fn start() {
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: 0,
        SuppressExternalCodecs: 0,
    };
    let mut token = 0;
    // SAFETY: both structures live across the call. GDI+ stays until exit.
    unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
}

/// An icon ready to draw.
#[derive(Clone)]
pub struct Picture {
    size: (i32, i32),
    /// Premultiplied BGRA.
    pixels: std::rc::Rc<Vec<u8>>,
}

impl Picture {
    pub fn from_rgba(width: usize, height: usize, mut pixels: Vec<u8>) -> Self {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Self {
            size: (width as i32, height as i32),
            pixels: pixels.into(),
        }
    }

    pub fn width(&self) -> i32 {
        self.size.0
    }

    /// Draws a tray icon into pixels of our own, at the size it was made.
    /// Stretching it here would repeat pixels; `Canvas::picture` smooths.
    pub fn from_icon(icon: HICON) -> Option<Self> {
        let side = icon_side(icon)?;
        let canvas = Canvas::new(side, side)?;
        // SAFETY: a stale icon only makes this draw nothing.
        unsafe {
            DrawIconEx(canvas.dc, 0, 0, icon, side, side, 0, null_mut(), DI_NORMAL);
            GdiFlush();
        }
        let mut pixels = canvas.pixels().to_vec();
        // Old icons have no transparency of their own.
        if pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                if pixel[..3] != [0, 0, 0] {
                    pixel[3] = 255;
                }
            }
        }
        Some(Self {
            size: (side, side),
            pixels: pixels.into(),
        })
    }
}

/// How many pixels across an icon is.
fn icon_side(icon: HICON) -> Option<i32> {
    // SAFETY: the structures are filled by the calls, and the two bitmaps that
    // come back are ours to delete.
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        // An old black and white icon has a mask only.
        let bitmap = if info.hbmColor.is_null() {
            info.hbmMask
        } else {
            info.hbmColor
        };
        let mut size: BITMAP = std::mem::zeroed();
        let read = GetObjectW(bitmap, size_of::<BITMAP>() as i32, (&raw mut size).cast());
        DeleteObject(info.hbmColor);
        DeleteObject(info.hbmMask);
        (read != 0 && size.bmWidth > 0).then_some(size.bmWidth)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    pub fn holds(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

pub struct Canvas {
    pub width: i32,
    pub height: i32,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    image: *mut GpBitmap,
    graphics: *mut GpGraphics,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let (width, height) = (width.max(1), height.max(1));
        // SAFETY: the header describes the pixels we then use; everything made
        // here is freed by `drop`, which also copes with a part failure.
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            // Negative puts the top row first.
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let dc = CreateCompatibleDC(null_mut());
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let mut canvas = Self {
                width,
                height,
                dc,
                bitmap,
                old: SelectObject(dc, bitmap),
                bits: bits.cast(),
                image: null_mut(),
                graphics: null_mut(),
            };
            GdipCreateBitmapFromScan0(
                width,
                height,
                width * 4,
                FORMAT,
                canvas.bits,
                &mut canvas.image,
            );
            GdipGetImageGraphicsContext(canvas.image.cast(), &mut canvas.graphics);
            GdipSetSmoothingMode(canvas.graphics, SmoothingModeAntiAlias);
            GdipSetTextRenderingHint(canvas.graphics, TextRenderingHintAntiAliasGridFit);
            GdipSetInterpolationMode(canvas.graphics, InterpolationModeHighQualityBicubic);
            // Without this a shrunk icon's edges come out jagged.
            GdipSetPixelOffsetMode(canvas.graphics, PixelOffsetModeHighQuality);
            Some(canvas)
        }
    }

    /// What has been drawn, to draw again elsewhere.
    pub fn into_picture(self) -> Picture {
        // SAFETY: waits for drawing to finish.
        unsafe { GdiFlush() };
        Picture {
            size: (self.width, self.height),
            pixels: self.pixels().to_vec().into(),
        }
    }

    pub fn pixels(&self) -> &[u8] {
        // SAFETY: the bitmap holds this many bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.bits, (self.width * self.height * 4) as usize) }
    }

    fn path(area: Area, radius: i32) -> *mut GpPath {
        let d = (radius * 2).min(area.w).min(area.h).max(1);
        let (right, bottom) = (area.x + area.w - d, area.y + area.h - d);
        let mut path = null_mut();
        // SAFETY: the path is deleted by the caller.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArcI(path, area.x, area.y, d, d, 180.0, 90.0);
            GdipAddPathArcI(path, right, area.y, d, d, 270.0, 90.0);
            GdipAddPathArcI(path, right, bottom, d, d, 0.0, 90.0);
            GdipAddPathArcI(path, area.x, bottom, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
        }
        path
    }

    /// Fills `area` with whatever `color` says for each place in it, given how
    /// far across and down that is, from 0 to 1. Colours are `0xRRGGBB`.
    pub fn shade(&self, area: Area, color: impl Fn(f32, f32) -> u32) {
        let (w, h) = (area.w.max(1), area.h.max(1));
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let across = x as f32 / (w - 1).max(1) as f32;
                let down = y as f32 / (h - 1).max(1) as f32;
                let [_, r, g, b] = color(across, down).to_be_bytes();
                pixels.extend_from_slice(&[r, g, b, 0xFF]);
            }
        }
        self.picture(&Picture::from_rgba(w as usize, h as usize, pixels), area);
    }

    /// A filled rectangle with rounded corners; colours are `0xAARRGGBB`.
    pub fn fill(&self, area: Area, radius: i32, color: u32) {
        let path = Self::path(area, radius);
        let mut brush = null_mut();
        // SAFETY: made, used and deleted here.
        unsafe {
            GdipCreateSolidFill(color, &mut brush);
            GdipFillPath(self.graphics, brush.cast(), path);
            GdipDeleteBrush(brush.cast());
            GdipDeletePath(path);
        }
    }

    pub fn outline(&self, area: Area, radius: i32, color: u32) {
        let area = Area {
            w: area.w - 1,
            h: area.h - 1,
            ..area
        };
        let path = Self::path(area, radius);
        let mut pen = null_mut();
        // SAFETY: made, used and deleted here.
        unsafe {
            GdipCreatePen1(color, 1.0, UnitPixel, &mut pen);
            GdipDrawPath(self.graphics, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }

    pub fn picture(&self, picture: &Picture, area: Area) {
        let (w, h) = picture.size;
        let mut image: *mut GpBitmap = null_mut();
        // SAFETY: the pixels outlive the image, which only reads them.
        unsafe {
            GdipCreateBitmapFromScan0(w, h, w * 4, FORMAT, picture.pixels.as_ptr(), &mut image);
            GdipDrawImageRectI(self.graphics, image.cast(), area.x, area.y, area.w, area.h);
            GdipDisposeImage(image.cast());
        }
    }

    /// One line centred in `area`.
    pub fn text(&self, area: Area, value: &str, face: &str, size: i32, color: u32) {
        self.line(area, value, face, size, color, StringAlignmentCenter);
    }

    fn line(&self, area: Area, value: &str, face: &str, size: i32, color: u32, align: i32) {
        let text = wide(value);
        let rect = RectF {
            X: area.x as f32,
            Y: area.y as f32,
            Width: area.w as f32,
            Height: area.h as f32,
        };
        // SAFETY: each object is made, used and deleted here.
        unsafe {
            with_font(face, size, |font, format| {
                GdipSetStringFormatAlign(format, align);
                let mut brush = null_mut();
                GdipCreateSolidFill(color, &mut brush);
                GdipDrawString(
                    self.graphics,
                    text.as_ptr(),
                    -1,
                    font,
                    &rect,
                    format,
                    brush.cast(),
                );
                GdipDeleteBrush(brush.cast());
            });
        }
    }

    /// One line starting at the left of `area`, centred top to bottom.
    pub fn words(&self, area: Area, value: &str, face: &str, size: i32, color: u32) {
        self.line(area, value, face, size, color, StringAlignmentNear);
    }

    /// How wide a line of text comes out.
    pub fn measure(&self, value: &str, face: &str, size: i32) -> i32 {
        let text = wide(value);
        let room = RectF {
            X: 0.0,
            Y: 0.0,
            Width: 4000.0,
            Height: 200.0,
        };
        let mut used = room;
        // SAFETY: as in `text`.
        unsafe {
            with_font(face, size, |font, format| {
                GdipMeasureString(
                    self.graphics,
                    text.as_ptr(),
                    -1,
                    font,
                    &room,
                    format,
                    &mut used,
                    null_mut(),
                    null_mut(),
                );
            });
        }
        used.Width.ceil() as i32
    }

    /// Copies what has been drawn, for an ordinary window painting itself.
    pub fn copy_to(&self, dc: HDC) {
        // SAFETY: both hold the bitmap for the length of the call.
        unsafe {
            GdiFlush();
            BitBlt(dc, 0, 0, self.width, self.height, self.dc, 0, 0, SRCCOPY);
        }
    }

    /// Puts the picture on a layered window at this place on the screen.
    pub fn show(&self, window: HWND, x: i32, y: i32) {
        self.show_faded(window, x, y, 255);
    }

    /// As `show`, with the whole window let through by `alpha`.
    pub fn show_faded(&self, window: HWND, x: i32, y: i32, alpha: u8) {
        let place = POINT { x, y };
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let from = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: all of it lives across the call.
        unsafe {
            GdiFlush();
            UpdateLayeredWindow(
                window,
                null_mut(),
                &place,
                &size,
                self.dc,
                &from,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }
}

/// SAFETY: GDI+ must have been started.
unsafe fn with_font(face: &str, size: i32, draw: impl FnOnce(*mut GpFont, *mut GpStringFormat)) {
    let face = wide(face);
    let (mut family, mut font, mut format) = (null_mut(), null_mut(), null_mut());
    // SAFETY: the name is null terminated; everything made here is deleted here.
    unsafe {
        GdipCreateFontFamilyFromName(face.as_ptr(), null_mut(), &mut family);
        GdipCreateFont(family, size as f32, FontStyleRegular, UnitPixel, &mut font);
        GdipCreateStringFormat(StringFormatFlagsNoWrap, 0, &mut format);
        GdipSetStringFormatAlign(format, StringAlignmentCenter);
        GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
        GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
        draw(font, format);
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(family);
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: made in `new`; null GDI+ handles are refused harmlessly.
        unsafe {
            GdipDeleteGraphics(self.graphics);
            GdipDisposeImage(self.image.cast());
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIcon, DestroyIcon};

    use super::*;

    #[test]
    fn an_icon_is_read_at_its_own_size() {
        start();
        for side in [16, 20, 32, 48] {
            let colour = vec![0xFFu8; (side * side * 4) as usize];
            let mask = vec![0u8; (side * side / 8) as usize];
            // SAFETY: both buffers cover an icon of this size; it is destroyed below.
            unsafe {
                let icon = CreateIcon(
                    null_mut(),
                    side,
                    side,
                    1,
                    32,
                    mask.as_ptr(),
                    colour.as_ptr(),
                );
                let picture = Picture::from_icon(icon).unwrap();
                assert_eq!(picture.width(), side);
                DestroyIcon(icon);
            }
        }
    }
}
