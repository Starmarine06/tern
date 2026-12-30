//! The dock's own task view: every open window as a live picture, to switch to
//! or close.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_DELETE, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;

use tern_win::apps;

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::preview;

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
/// Ids of the close crosses start here; cards are their place in the list.
const CLOSE: usize = 10_000;

/// Where `count` cards go on a screen of `width` by `height`: as large as they
/// can be at one shape, in rows, centred. Also how many to a row.
fn grid(count: usize, width: i32, height: i32, gap: i32) -> (Vec<Area>, usize) {
    let count = count.max(1);
    let best = (1..=count)
        .map(|across| {
            let down = count.div_ceil(across);
            let wide = (width - gap * (across as i32 + 1)) / across as i32;
            let tall = (height - gap * (down as i32 + 1)) / down as i32;
            // Sixteen by ten, and never more than a third of the screen.
            (wide.min(tall * 16 / 10).min(width / 3).max(1), across)
        })
        .max_by_key(|&(wide, across)| (wide, count - across))
        .unwrap_or((1, 1));
    let (wide, across) = best;
    let tall = wide * 10 / 16;
    let down = count.div_ceil(across) as i32;
    let top = (height - down * tall - (down - 1) * gap) / 2;
    let cards = (0..count)
        .map(|n| {
            let row = n / across;
            let in_row = (count - row * across).min(across) as i32;
            let left = (width - in_row * wide - (in_row - 1) * gap) / 2;
            Area {
                x: left + (n % across) as i32 * (wide + gap),
                y: top + row as i32 * (tall + gap),
                w: wide,
                h: tall,
            }
        })
        .collect();
    (cards, across)
}

fn cross(card: Area) -> Area {
    let side = ui(26);
    Area {
        x: card.x + card.w - side - ui(4),
        y: card.y + ui(4),
        w: side,
        h: side,
    }
}

struct Tasks {
    look: Look,
    windows: Vec<(isize, String)>,
    cards: Vec<Area>,
    across: usize,
    chosen: usize,
    hits: Vec<(Area, usize)>,
    thumbs: Vec<isize>,
    window: isize,
    size: (i32, i32),
}

impl Tasks {
    /// Places the cards and asks for their pictures again.
    fn arrange(&mut self) {
        let (cards, across) = grid(self.windows.len(), self.size.0, self.size.1, ui(20));
        (self.cards, self.across) = (cards, across);
        preview::release(std::mem::take(&mut self.thumbs));
        self.thumbs = preview::register(self.window as HWND, &self.windows, &self.cards);
    }

    fn switch(&self, n: usize) -> After {
        match self.windows.get(n) {
            Some(&(window, _)) => {
                apps::switch_to(window, 0);
                After::Close
            }
            None => After::Stay,
        }
    }

    fn close(&mut self, n: usize) {
        if n < self.windows.len() {
            apps::close(self.windows.remove(n).0);
            self.chosen = self.chosen.min(self.windows.len().saturating_sub(1));
            self.arrange();
        }
    }
}

impl View for Tasks {
    fn paint(&mut self, canvas: &Canvas, hover: Option<usize>) {
        let look = self.look;
        let whole = Area {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        canvas.fill(whole, 0, look.surface(0) | 0xFF00_0000);
        self.hits.clear();
        if self.windows.is_empty() {
            canvas.text(whole, "No open windows", WORDS, ui(18), look.ink(160));
        }
        for (n, (&card, (handle, title))) in self.cards.iter().zip(&self.windows).enumerate() {
            let lit = n == self.chosen || hover == Some(n) || hover == Some(CLOSE + n);
            canvas.fill(
                card,
                look.corner(ui(10)),
                look.ink(if lit { 45 } else { 16 }),
            );
            let head = Area {
                x: card.x + ui(10),
                y: card.y + ui(4),
                w: card.w - ui(48),
                h: ui(26),
            };
            canvas.words(head, title, WORDS, ui(12), look.ink(240));
            let close = cross(card);
            if hover == Some(CLOSE + n) {
                canvas.fill(close, look.corner(ui(6)), 0xFFC4_2B1C);
            }
            canvas.text(close, "\u{E8BB}", SYMBOLS, ui(10), look.ink(220));
            // A minimised window has no picture to show.
            // SAFETY: a stale handle reads as not minimised.
            if unsafe { IsIconic(*handle as HWND) } != 0 {
                canvas.text(card, "Minimised", WORDS, ui(12), look.ink(130));
            }
            self.hits.push((card, n));
            self.hits.push((close, CLOSE + n));
        }
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        if id >= CLOSE {
            self.close(id - CLOSE);
            return After::Stay;
        }
        self.switch(id)
    }

    fn key(&mut self, key: u16) -> After {
        let count = self.windows.len();
        if count == 0 {
            return After::Stay;
        }
        match key {
            VK_RETURN => return self.switch(self.chosen),
            VK_DELETE => self.close(self.chosen),
            VK_RIGHT | VK_TAB => self.chosen = (self.chosen + 1) % count,
            VK_LEFT => self.chosen = (self.chosen + count - 1) % count,
            VK_DOWN => self.chosen = (self.chosen + self.across).min(count - 1),
            VK_UP => self.chosen = self.chosen.saturating_sub(self.across),
            _ => {}
        }
        After::Stay
    }

    fn opened(&mut self, window: HWND) {
        self.window = window as isize;
        self.arrange();
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        preview::release(std::mem::take(&mut self.thumbs));
    }
}

/// Opens over the whole screen, or closes if open.
pub fn toggle(look: Look) {
    if panel::close(Kind::Tasks) {
        return;
    }
    let windows: Vec<(isize, String)> = apps::windows()
        .into_iter()
        .map(|w| (w.handle, w.title))
        .collect();
    let size = dock::screen_size();
    let view = Tasks {
        look,
        // The one behind the window in front, as Alt+Tab offers.
        chosen: 1.min(windows.len().saturating_sub(1)),
        windows,
        cards: Vec::new(),
        across: 1,
        hits: Vec::new(),
        thumbs: Vec::new(),
        window: 0,
        size,
    };
    panel::show(Kind::Tasks, Box::new(view), dock::rect_at(0, 0, size));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fit_the_screen_without_overlapping() {
        for count in [1, 2, 5, 9, 30] {
            let (cards, across) = grid(count, 1920, 1080, 20);
            assert_eq!(cards.len(), count);
            assert!(across >= 1);
            for (n, a) in cards.iter().enumerate() {
                assert!(a.x >= 0 && a.y >= 0 && a.x + a.w <= 1920 && a.y + a.h <= 1080);
                for b in &cards[n + 1..] {
                    assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y);
                }
            }
        }
    }
}
