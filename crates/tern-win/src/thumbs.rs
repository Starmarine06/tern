//! Thumbnails from Windows, the same ones Explorer shows: pictures, videos, PDFs
//! and anything else with a thumbnail handler, falling back to the file's icon.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};
use windows::core::PCWSTR;

use crate::wide;

pub struct Image {
    pub width: usize,
    pub height: usize,
    /// Premultiplied RGBA, top row first.
    pub rgba: Vec<u8>,
}

/// Path, size in pixels, and whether to give the icon rather than a thumbnail.
pub type Key = (PathBuf, u32, bool);

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

pub struct Thumbs {
    queue: Queue,
    ready: Receiver<(Key, Option<Image>)>,
}

impl Thumbs {
    pub fn new(wake: impl Fn() + Send + Clone + 'static) -> Self {
        let queue: Queue = Arc::default();
        let (send, ready) = channel();
        let shared = queue.clone();
        std::thread::spawn(move || {
            // Windows' icon system can hand out a blank page if several threads
            // hit it cold, and that would be cached. One thread goes first.
            // SAFETY: COM stays initialised for the life of this worker.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
            load(Path::new(&windows), 32, true);
            for _ in 0..2 {
                let (queue, send, wake) = (shared.clone(), send.clone(), wake.clone());
                std::thread::spawn(move || work(&queue, &send, &wake));
            }
            work(&shared, &send, &wake);
        });
        Self { queue, ready }
    }

    /// The newest request is served first, so what is on screen wins.
    pub fn request(&self, path: &Path, size: u32, icon: bool) {
        let (list, waiting) = &*self.queue;
        if let Ok(mut list) = list.lock() {
            list.push((path.to_path_buf(), size, icon));
            waiting.notify_one();
        }
    }

    pub fn finished(&self) -> impl Iterator<Item = (Key, Option<Image>)> + '_ {
        self.ready.try_iter()
    }
}

fn work(queue: &Queue, send: &Sender<(Key, Option<Image>)>, wake: &impl Fn()) {
    // SAFETY: COM stays initialised for the life of this worker.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let (list, waiting) = &**queue;
    loop {
        let key = {
            let Ok(mut list) = list.lock() else { return };
            loop {
                match list.pop() {
                    Some(key) => break key,
                    None => match waiting.wait(list) {
                        Ok(next) => list = next,
                        Err(_) => return,
                    },
                }
            }
        };
        let image = load(&key.0, key.1, key.2);
        // The window has closed.
        if send.send((key, image)).is_err() {
            return;
        }
        wake();
    }
}

/// Blocks; call from a thread with COM initialised.
pub fn load(path: &Path, size: u32, icon: bool) -> Option<Image> {
    let path = wide(path);
    let side = size as i32;
    // SAFETY: the path is null terminated; the bitmap returned is ours to delete.
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        let flags = if icon {
            SIIGBF_ICONONLY
        } else {
            SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK
        };
        let bitmap = factory.GetImage(SIZE { cx: side, cy: side }, flags).ok()?;
        let image = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        image
    }
}

fn pixels(bitmap: HBITMAP) -> Option<Image> {
    let mut info = BITMAP::default();
    // SAFETY: the buffer sizes match what is declared to each call, and the
    // device context is released before returning.
    unsafe {
        let wrote = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        );
        if wrote == 0 || info.bmWidth <= 0 || info.bmHeight == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight.abs());
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative asks for the top row first.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; width as usize * height as usize * 4];
        let screen = GetDC(None);
        let lines = GetDIBits(
            screen,
            bitmap,
            0,
            height as u32,
            Some(data.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        if lines == 0 {
            return None;
        }
        // Windows gives BGRA; some handlers leave alpha empty for opaque images.
        let opaque = data.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            if opaque {
                pixel[3] = 255;
            }
        }
        Some(Image {
            width: width as usize,
            height: height as usize,
            rgba: data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_returns_an_image_for_a_file() {
        let file = std::env::temp_dir().join(format!("tern-thumb-{}.txt", std::process::id()));
        std::fs::write(&file, "hello").unwrap();
        let thumbs = Thumbs::new(|| {});
        thumbs.request(&file, 32, true);
        let (_, image) = thumbs
            .ready
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap();
        let image = image.expect("at least an icon");
        assert_eq!(image.rgba.len(), image.width * image.height * 4);
        assert!(image.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
        std::fs::remove_file(file).unwrap();
    }
}
