//! The brightness of a laptop's own screen. Desktop monitors have no such
//! device, and then there is nothing to show.

use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::w;

const QUERY: u32 = 0x0023_0498;
const SET: u32 = 0x0023_049C;

fn with<T>(act: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    // SAFETY: a constant name; the handle is closed below.
    unsafe {
        let device = CreateFileW(
            w!("\\\\.\\LCD"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let result = act(device);
        let _ = CloseHandle(device);
        result
    }
}

/// From 0 to 100.
pub fn brightness() -> Option<u32> {
    with(|device| {
        // Which supply is in force, then the level on mains and on battery.
        let mut now = [0u8; 3];
        let mut got = 0;
        // SAFETY: the buffer and its size.
        unsafe {
            DeviceIoControl(
                device,
                QUERY,
                None,
                0,
                Some(now.as_mut_ptr().cast()),
                3,
                Some(&mut got),
                None,
            )
            .ok()?;
        }
        Some(u32::from(if now[0] == 2 { now[2] } else { now[1] }))
    })
}

pub fn set_brightness(percent: u32) {
    let level = percent.min(100) as u8;
    // Both supplies, so that unplugging does not undo it.
    let wanted = [3u8, level, level];
    with(|device| {
        let mut got = 0;
        // SAFETY: the buffer and its size.
        unsafe {
            DeviceIoControl(
                device,
                SET,
                Some(wanted.as_ptr().cast()),
                3,
                None,
                0,
                Some(&mut got),
                None,
            )
            .ok()
        }
    });
}
