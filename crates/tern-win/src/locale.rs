//! Dates and times written the way the user has set them up in Windows.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::{
    DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::PCWSTR;

/// The time in this PC's time zone, with daylight saving as it was on that date.
fn local(time: SystemTime) -> Option<SYSTEMTIME> {
    const TO_1970: u64 = 116_444_736_000_000_000;
    let since = time.duration_since(UNIX_EPOCH).ok()?;
    let ticks = u64::try_from(since.as_nanos() / 100).ok()? + TO_1970;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain structures passed by reference; no time zone means this PC's.
    unsafe {
        FileTimeToSystemTime(&file, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut here).ok()?;
    }
    Some(here)
}

fn text(buffer: &[u16], written: i32) -> Option<&[u16]> {
    // The count includes the closing null.
    buffer.get(..usize::try_from(written).ok()?.checked_sub(1)?)
}

/// The short date and the time without seconds, in the user's own formats.
pub fn date_time(time: SystemTime) -> String {
    let Some(at) = local(time) else {
        return String::new();
    };
    let (mut date, mut clock) = ([0u16; 80], [0u16; 80]);
    // SAFETY: no locale name means the user's default; buffers carry their sizes.
    let (date_len, clock_len) = unsafe {
        (
            GetDateFormatEx(
                PCWSTR::null(),
                DATE_SHORTDATE,
                Some(&at),
                PCWSTR::null(),
                Some(&mut date),
                PCWSTR::null(),
            ),
            GetTimeFormatEx(
                PCWSTR::null(),
                TIME_NOSECONDS,
                Some(&at),
                PCWSTR::null(),
                Some(&mut clock),
            ),
        )
    };
    let part =
        |buffer: &[u16], len| text(buffer, len).map_or_else(String::new, String::from_utf16_lossy);
    format!("{} {}", part(&date, date_len), part(&clock, clock_len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn writes_a_date_and_time_in_some_local_format() {
        // Mid June 2030, far from any year boundary in every time zone.
        let shown = date_time(UNIX_EPOCH + Duration::from_secs(1_907_755_200));
        assert!(shown.contains("30"), "{shown}");
        assert!(shown.contains(':') || shown.contains('.'), "{shown}");
    }
}
