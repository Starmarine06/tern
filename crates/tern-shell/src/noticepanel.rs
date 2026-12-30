//! The panel behind the bell: the notifications Windows is holding, and nothing
//! else.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use tern_win::{locale, notices};

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::place;

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 360;
const PAD: i32 = 12;
const HEAD: i32 = 40;
const CARD: i32 = 74;
const CARDS: usize = 5;
const FOOT: i32 = 44;

const CLEAR: usize = 1;
const SETTINGS: usize = 2;
const DISMISS: usize = 100;
const OPEN: usize = 10_000;

/// `None` until Windows has answered; `Some(None)` if it would not.
static HELD: Mutex<Option<Option<Vec<notices::Notice>>>> = Mutex::new(None);
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Does `act` away from the dock, then reads the list again and shows it.
fn gather(act: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        act();
        let now = notices::list();
        if let Ok(mut held) = HELD.lock() {
            *held = Some(now);
        }
        let window = WINDOW.load(Ordering::Relaxed) as HWND;
        // SAFETY: a window that has gone takes no message.
        unsafe { PostMessageW(window, panel::WM_REFRESH, 0, 0) };
    });
}

struct Notices {
    look: Look,
    top: usize,
    hits: Vec<(Area, usize)>,
}

impl View for Notices {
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
        let row = |y, h| Area {
            x: pad,
            y,
            w: canvas.width - pad * 2,
            h,
        };
        canvas.words(row(ui(6), ui(HEAD)), "Notifications", WORDS, ui(15), ink);
        let held = HELD.lock();
        let list = held.as_ref().ok().and_then(|h| h.as_ref());
        let empty = match list {
            None => Some("Loading\u{2026}"),
            Some(None) => Some("Windows will not let these be read."),
            Some(Some(all)) if all.is_empty() => Some("No new notifications"),
            Some(Some(_)) => None,
        };
        let body = row(ui(HEAD + 6), ui(CARD * CARDS as i32));
        if let Some(words) = empty {
            canvas.text(body, words, WORDS, ui(12), look.ink(150));
        }
        if let Some(Some(all)) = list
            && !all.is_empty()
        {
            let clear = Area {
                x: canvas.width - pad - ui(84),
                y: ui(12),
                w: ui(84),
                h: ui(28),
            };
            self.hits.push((clear, CLEAR));
            let lit = hover == Some(CLEAR);
            canvas.fill(
                clear,
                look.corner(ui(7)),
                look.ink(if lit { 40 } else { 18 }),
            );
            canvas.text(clear, "Clear all", WORDS, ui(11), ink);
            self.top = self.top.min(all.len().saturating_sub(CARDS));
            for (n, notice) in all.iter().enumerate().skip(self.top).take(CARDS) {
                let id = notice.id as usize;
                let card = Area {
                    h: ui(CARD - 6),
                    ..row(body.y + ui(CARD) * (n - self.top) as i32, 0)
                };
                let cross = Area {
                    x: card.x + card.w - ui(30),
                    y: card.y + ui(4),
                    w: ui(26),
                    h: ui(24),
                };
                self.hits.push((card, OPEN + id));
                self.hits.push((cross, DISMISS + n));
                let lit = hover == Some(OPEN + id) || hover == Some(DISMISS + n);
                canvas.fill(
                    card,
                    look.corner(ui(9)),
                    look.ink(if lit { 30 } else { 16 }),
                );
                if hover == Some(DISMISS + n) {
                    canvas.fill(cross, ui(6), look.ink(40));
                }
                canvas.text(cross, "\u{E711}", SYMBOLS, ui(9), look.ink(190));
                let line = |y, h| Area {
                    x: card.x + ui(10),
                    y: card.y + y,
                    w: card.w - ui(20),
                    h,
                };
                let (date, time) = locale::clock(notice.at);
                let (today, _) = locale::clock(std::time::SystemTime::now());
                let when = if date == today { time } else { date };
                let from = Area {
                    w: card.w - ui(48),
                    ..line(ui(4), ui(20))
                };
                let head = format!("{}  \u{00B7}  {when}", notice.app);
                canvas.words(from, &head, WORDS, ui(10), look.ink(150));
                canvas.words(line(ui(24), ui(20)), &notice.title, WORDS, ui(12), ink);
                canvas.words(
                    line(ui(43), ui(20)),
                    &notice.body,
                    WORDS,
                    ui(11),
                    look.ink(185),
                );
            }
        }
        let foot = row(canvas.height - ui(FOOT - 6), ui(32));
        self.hits.push((foot, SETTINGS));
        let lit = hover == Some(SETTINGS);
        canvas.fill(
            foot,
            look.corner(ui(8)),
            look.ink(if lit { 40 } else { 18 }),
        );
        canvas.text(foot, "Notification settings", WORDS, ui(12), ink);
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        let held = HELD.lock();
        let all = held
            .as_ref()
            .ok()
            .and_then(|h| h.as_ref())
            .and_then(|h| h.as_ref());
        match id {
            SETTINGS => {
                dock::launch(Path::new("ms-settings:notifications"));
                After::Close
            }
            CLEAR => {
                gather(notices::clear);
                After::Stay
            }
            DISMISS..OPEN => {
                if let Some(notice) = all.and_then(|a| a.get(id - DISMISS)) {
                    let gone = notice.id;
                    gather(move || notices::dismiss(gone));
                }
                After::Stay
            }
            _ => {
                let found = all.and_then(|a| a.iter().find(|n| OPEN + n.id as usize == id));
                match found.filter(|n| !n.app_id.is_empty()) {
                    Some(notice) => {
                        let app = format!("shell:AppsFolder\\{}", notice.app_id);
                        dock::launch(Path::new(&app));
                        After::Close
                    }
                    None => After::Stay,
                }
            }
        }
    }

    fn key(&mut self, key: u16) -> After {
        match key {
            VK_UP => self.top = self.top.saturating_sub(1),
            VK_DOWN => self.top += 1,
            _ => {}
        }
        After::Stay
    }

    fn wheel(&mut self, up: bool) {
        self.top = if up {
            self.top.saturating_sub(1)
        } else {
            self.top + 1
        };
    }

    fn opened(&mut self, window: HWND) {
        WINDOW.store(window as isize, Ordering::Relaxed);
    }
}

/// Opens beside the pill, or closes if open.
pub fn toggle(look: Look) {
    if panel::close(Kind::Notices) {
        return;
    }
    let view = Notices {
        look,
        top: 0,
        hits: Vec::new(),
    };
    let size = (ui(WIDE), ui(HEAD + 6 + CARD * CARDS as i32 + FOOT));
    let (x, y) = place::popup(
        dock::edge(),
        dock::screen_size(),
        dock::clearance(),
        ui(8),
        dock::pill_at(),
        size,
    );
    panel::show(Kind::Notices, Box::new(view), dock::rect_at(x, y, size));
    gather(|| {});
}
