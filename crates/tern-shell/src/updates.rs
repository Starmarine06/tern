//! Holding Windows updates, and the restarts they force, for five weeks. It
//! writes the same values the pause button in Settings does. Microsoft does not
//! document them, and they belong to the whole PC, so Windows asks first.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::tray::wide;

const KEY: &str = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";
/// The longest Settings itself offers.
const PAUSE: Duration = Duration::from_secs(35 * 24 * 60 * 60);
const STARTS: [&str; 3] = [
    "PauseUpdatesStartTime",
    "PauseFeatureUpdatesStartTime",
    "PauseQualityUpdatesStartTime",
];
const ENDS: [&str; 3] = [
    "PauseUpdatesExpiryTime",
    "PauseFeatureUpdatesEndTime",
    "PauseQualityUpdatesEndTime",
];

/// A time as Windows Update writes it: `2026-12-30T09:05:00Z`.
fn stamp(at: SystemTime) -> String {
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days since 1970 to a date, counting years from March.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Whether updates are paused now.
pub fn paused() -> bool {
    let (key, name) = (wide(KEY), wide(ENDS[0]));
    let mut text = [0u16; 64];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the buffer's size is passed and updated.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let len = (size as usize / 2).saturating_sub(1);
    // Times written this way sort as text.
    code == ERROR_SUCCESS && String::from_utf16_lossy(&text[..len]) > stamp(SystemTime::now())
}

/// What `cmd` is asked to run to pause from `now`, or to resume.
fn command(pause: bool, now: SystemTime) -> String {
    let key = format!(r#""HKLM\{KEY}""#);
    let each: Vec<String> = STARTS
        .iter()
        .map(|name| (name, stamp(now)))
        .chain(ENDS.iter().map(|name| (name, stamp(now + PAUSE))))
        .map(|(name, time)| match pause {
            true => format!("reg add {key} /v {name} /t REG_SZ /d {time} /f /reg:64"),
            false => format!("reg delete {key} /v {name} /f /reg:64"),
        })
        .collect();
    // A value already gone must not stop the rest from going.
    format!("/c {}", each.join(if pause { " && " } else { " & " }))
}

/// Pauses or resumes. Windows shows its administrator question first.
pub fn set(pause: bool) {
    let (verb, file) = (wide("runas"), wide("cmd.exe"));
    let params = wide(&command(pause, SystemTime::now()));
    // SAFETY: the strings are null terminated and live across the call.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_HIDE,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn times_are_written_as_windows_writes_them() {
        assert_eq!(stamp(at(0)), "1970-01-01T00:00:00Z");
        assert_eq!(stamp(at(951_827_696)), "2000-02-29T12:34:56Z");
        assert_eq!(stamp(at(1_798_761_599)), "2026-12-31T23:59:59Z");
    }

    #[test]
    fn pausing_sets_every_value_and_resuming_removes_them() {
        let pause = command(true, at(0));
        assert_eq!(pause.matches("reg add").count(), 6);
        assert!(pause.contains("PauseUpdatesExpiryTime /t REG_SZ /d 1970-02-05T00:00:00Z"));
        assert_eq!(command(false, at(0)).matches("reg delete").count(), 6);
    }
}
