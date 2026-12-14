//! Sidebar contents: the user's folders and the drives.

use std::path::PathBuf;

use tern_ui::icon;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
};

pub struct Place {
    pub icon: &'static str,
    pub name: String,
    pub path: PathBuf,
}

pub struct Drive {
    pub path: PathBuf,
    pub name: String,
    pub free: u64,
    pub total: u64,
}

pub fn folders() -> Vec<Place> {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "My folder".into());
    // `dirs` asks Windows, so folders moved to OneDrive or another drive resolve correctly.
    [
        (icon::FOLDER, user.as_str(), dirs::home_dir()),
        (icon::DESKTOP, "Desktop", dirs::desktop_dir()),
        (icon::DOWNLOADS, "Downloads", dirs::download_dir()),
        (icon::DOCUMENT, "Documents", dirs::document_dir()),
        (icon::PICTURE, "Pictures", dirs::picture_dir()),
        (icon::MUSIC, "Music", dirs::audio_dir()),
        (icon::VIDEO, "Videos", dirs::video_dir()),
    ]
    .into_iter()
    .filter_map(|(icon, name, path): (_, &str, _)| {
        Some(Place {
            icon,
            name: name.to_owned(),
            path: path?,
        })
    })
    .collect()
}

/// Internal drives, which are what search indexes. Network and removable drives
/// are left out: they are slow and come and go.
pub fn fixed_roots() -> Vec<PathBuf> {
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: takes no arguments and returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| format!("{}:\\", char::from(b'A' + bit)))
        .filter(|root| {
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: `wide` is null terminated.
            unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
        })
        .map(PathBuf::from)
        .collect()
}

/// Can stall on a dead network drive, so call it off the UI thread.
pub fn drives() -> Vec<Drive> {
    // SAFETY: takes no arguments and returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .filter_map(|bit| {
            let letter = char::from(b'A' + bit);
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            let (mut free, mut total) = (0u64, 0u64);
            // SAFETY: `wide` is null terminated and the out pointers are valid for the call.
            let ok = unsafe {
                GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
            };
            (ok != 0).then(|| Drive {
                path: root.into(),
                name: format!("{letter}:"),
                free,
                total,
            })
        })
        .collect()
}
