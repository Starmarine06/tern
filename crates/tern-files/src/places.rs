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

#[derive(Clone)]
pub struct Drive {
    pub path: PathBuf,
    /// `C:`, or `Z: share` for a mapped one.
    pub name: String,
    pub free: u64,
    /// Zero while unknown or unreachable.
    pub total: u64,
    /// `\\server\share` for a mapped drive.
    pub remote: Option<String>,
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

const DRIVE_REMOTE: u32 = 4;

fn letters() -> impl Iterator<Item = char> {
    // SAFETY: takes no arguments and returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(move |bit| mask & (1 << bit) != 0)
        .map(|bit| char::from(b'A' + bit))
}

fn kind(root: &str) -> u32 {
    let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is null terminated.
    unsafe { GetDriveTypeW(wide.as_ptr()) }
}

fn space(root: &str) -> Option<(u64, u64)> {
    let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: `wide` is null terminated and the out pointers are valid for the call.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (ok != 0).then_some((free, total))
}

/// Reports the drive list as soon as it is known, then again as each network
/// drive answers. A dead server can take many seconds, so call it off the UI
/// thread.
pub fn drives(report: impl Fn(Vec<Drive>)) {
    let mut list: Vec<Drive> = letters()
        .filter_map(|letter| {
            let root = format!("{letter}:\\");
            let remote = (kind(&root) == DRIVE_REMOTE)
                .then(|| tern_win::network::target_of(&format!("{letter}:")))
                .flatten();
            let size = match remote {
                // Asked for below, once everything local is on screen.
                Some(_) => Some((0, 0)),
                // An empty card reader has no size and is left out.
                None => space(&root),
            };
            let (free, total) = size?;
            let name = match remote.as_deref().and_then(|r| r.rsplit('\\').next()) {
                Some(share) => format!("{letter}: {share}"),
                None => format!("{letter}:"),
            };
            Some(Drive {
                path: root.into(),
                name,
                free,
                total,
                remote,
            })
        })
        .collect();
    report(list.clone());
    for n in 0..list.len() {
        if list[n].remote.is_some()
            && let Some((free, total)) = list[n].path.to_str().and_then(space)
        {
            (list[n].free, list[n].total) = (free, total);
            report(list.clone());
        }
    }
}
