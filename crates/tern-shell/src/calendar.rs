//! The panel behind the clock: the time, the date and a month to look through.

use std::path::Path;
use std::time::SystemTime;

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_RIGHT};

use tern_win::locale;

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::place;

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 320;
const PAD: i32 = 14;
const NOW: i32 = 76;
const MONTH: i32 = 34;
const DAY: i32 = 32;

const EARLIER: usize = 1;
const LATER: usize = 2;
const TODAY: usize = 3;
const SETTINGS: usize = 4;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in(year: i32, month: i32) -> i32 {
    match month {
        2 => 28 + i32::from(leap(year)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The day of the week the month begins on, counting Monday as 0.
fn first_day(year: i32, month: i32) -> i32 {
    // Sakamoto's method, which counts from Sunday.
    const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = year - i32::from(month < 3);
    let sunday = (y + y / 4 - y / 100 + y / 400 + SHIFT[month as usize - 1] + 1) % 7;
    (sunday + 6) % 7
}

/// `by` months from a year and month.
fn turn(year: i32, month: i32, by: i32) -> (i32, i32) {
    let months = year * 12 + month - 1 + by;
    (months.div_euclid(12), months.rem_euclid(12) + 1)
}

fn today() -> (i32, i32, i32) {
    // SAFETY: fills the structure.
    let now = unsafe {
        let mut now: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut now);
        now
    };
    (now.wYear.into(), now.wMonth.into(), now.wDay.into())
}

struct Calendar {
    look: Look,
    /// The year and month on show.
    month: (i32, i32),
    hits: Vec<(Area, usize)>,
}

impl View for Calendar {
    fn paint(&mut self, canvas: &Canvas, hover: Option<usize>) {
        let look = self.look;
        let pad = ui(PAD);
        let ink = look.ink(240);
        let whole = Area {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        canvas.fill(whole, 0, look.surface(0) | 0xFF00_0000);
        self.hits.clear();
        let now = today();
        let row = |y, h| Area {
            x: pad,
            y,
            w: canvas.width - pad * 2,
            h,
        };
        let (_, time) = locale::clock(SystemTime::now());
        canvas.words(row(ui(8), ui(46)), &time, WORDS, ui(34), ink);
        let weekday = (first_day(now.0, now.1) + now.2 - 1) % 7;
        let date = format!(
            "{}, {} {} {}",
            DAYS[weekday as usize],
            now.2,
            MONTHS[now.1 as usize - 1],
            now.0
        );
        canvas.words(row(ui(54), ui(22)), &date, WORDS, ui(13), look.ink(170));
        let mut y = ui(8 + NOW);
        canvas.fill(row(y, 1), 0, look.ink(40));
        y += ui(6);

        let (year, month) = self.month;
        let title = Area {
            w: canvas.width - pad * 2 - ui(68),
            ..row(y, ui(MONTH))
        };
        self.hits.push((title, TODAY));
        let name = format!("{} {year}", MONTHS[month as usize - 1]);
        canvas.words(title, &name, WORDS, ui(14), ink);
        for (n, (id, arrow)) in [(EARLIER, "\u{E70E}"), (LATER, "\u{E70D}")]
            .into_iter()
            .enumerate()
        {
            let button = Area {
                x: canvas.width - pad - ui(64) + ui(34) * n as i32,
                y: y + ui(3),
                w: ui(30),
                h: ui(28),
            };
            self.hits.push((button, id));
            if hover == Some(id) {
                canvas.fill(button, look.corner(ui(6)), look.ink(40));
            }
            canvas.text(button, arrow, SYMBOLS, ui(11), ink);
        }
        y += ui(MONTH);
        let each = (canvas.width - pad * 2) / 7;
        let cell = |column: i32, line: i32| Area {
            x: pad + each * column,
            y: y + ui(DAY) * line,
            w: each,
            h: ui(DAY),
        };
        for (n, day) in DAYS.iter().enumerate() {
            canvas.text(cell(n as i32, 0), &day[..2], WORDS, ui(11), look.ink(140));
        }
        let skipped = first_day(year, month);
        for day in 1..=days_in(year, month) {
            let at = skipped + day - 1;
            let here = cell(at % 7, 1 + at / 7);
            let mut color = ink;
            if (year, month, day) == now {
                let side = ui(26);
                let dot = Area {
                    x: here.x + (here.w - side) / 2,
                    y: here.y + (here.h - side) / 2,
                    w: side,
                    h: side,
                };
                canvas.fill(dot, side / 2, look.accent());
                color = look.on_accent();
            }
            canvas.text(here, &day.to_string(), WORDS, ui(12), color);
        }
        let foot = row(canvas.height - ui(40), ui(32));
        self.hits.push((foot, SETTINGS));
        let lit = hover == Some(SETTINGS);
        canvas.fill(
            foot,
            look.corner(ui(8)),
            look.ink(if lit { 40 } else { 18 }),
        );
        canvas.text(foot, "Date and time settings", WORDS, ui(12), ink);
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        match id {
            EARLIER => self.month = turn(self.month.0, self.month.1, -1),
            LATER => self.month = turn(self.month.0, self.month.1, 1),
            TODAY => {
                let now = today();
                self.month = (now.0, now.1);
            }
            SETTINGS => {
                dock::launch(Path::new("ms-settings:dateandtime"));
                return After::Close;
            }
            _ => {}
        }
        After::Stay
    }

    fn key(&mut self, key: u16) -> After {
        match key {
            VK_LEFT => self.month = turn(self.month.0, self.month.1, -1),
            VK_RIGHT => self.month = turn(self.month.0, self.month.1, 1),
            _ => {}
        }
        After::Stay
    }

    fn wheel(&mut self, up: bool) {
        self.month = turn(self.month.0, self.month.1, if up { -1 } else { 1 });
    }
}

/// Opens beside the pill, or closes if open.
pub fn toggle(look: Look) {
    if panel::close(Kind::Calendar) {
        return;
    }
    // The clock, the month with up to six weeks, and the foot.
    let size = (ui(WIDE), ui(8 + NOW + 6 + MONTH + DAY * 7 + 48));
    let now = today();
    let view = Calendar {
        look,
        month: (now.0, now.1),
        hits: Vec::new(),
    };
    let (x, y) = place::popup(
        dock::edge(),
        dock::screen_size(),
        dock::clearance(),
        ui(8),
        dock::pill_at(),
        size,
    );
    panel::show(Kind::Calendar, Box::new(view), dock::rect_at(x, y, size));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_begin_on_the_right_day_and_turn_over_years() {
        // 1 December 2026 is a Tuesday, 1 February 2024 a Thursday.
        assert_eq!(first_day(2026, 12), 1);
        assert_eq!(first_day(2024, 2), 3);
        assert_eq!((days_in(2024, 2), days_in(2100, 2)), (29, 28));
        assert_eq!(turn(2026, 12, 1), (2027, 1));
        assert_eq!(turn(2027, 1, -1), (2026, 12));
    }
}
