//! The panel behind the Wi-Fi icon: the networks in reach, and joining one.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use tern_win::wifi::{self, Network, Security};
use tern_win::{clipboard, radios};

use crate::dock::{self, ui};
use crate::look::Look;
use crate::paint::{Area, Canvas};
use crate::panel::{self, After, Kind, View};
use crate::place;

const WORDS: &str = "Segoe UI";
const SYMBOLS: &str = "Segoe Fluent Icons";
const WIDE: i32 = 340;
const PAD: i32 = 12;
const HEAD: i32 = 44;
const ROW: i32 = 46;
/// How many rows fit; the one being joined takes two.
const ROWS: usize = 7;
const STATUS: i32 = 24;
const FOOT: i32 = 44;
/// The shortest and longest a Wi-Fi password can be.
const PASSWORD: (usize, usize) = (8, 63);

const SWITCH: usize = 1;
const SETTINGS: usize = 2;
const GO: usize = 3;
const PEEK: usize = 4;
const FIELD: usize = 5;
const NETWORK: usize = 100;

#[derive(Default)]
struct State {
    /// Whether the radio is on; `None` until asked, or without one.
    on: Option<bool>,
    list: Option<Vec<Network>>,
    asked: bool,
    message: String,
}

static STATE: Mutex<State> = Mutex::new(State {
    on: None,
    list: None,
    asked: false,
    message: String::new(),
});
static WINDOW: AtomicIsize = AtomicIsize::new(0);

fn change(act: impl FnOnce(&mut State)) {
    if let Ok(mut state) = STATE.lock() {
        act(&mut state);
    }
    let window = WINDOW.load(Ordering::Relaxed) as HWND;
    // SAFETY: a window that has gone takes no message.
    unsafe { PostMessageW(window, panel::WM_REFRESH, 0, 0) };
}

fn read() {
    let on = radios::is_on(radios::Kind::Wifi);
    let list = wifi::list();
    change(|state| {
        state.on = on;
        state.list = list;
        state.asked = true;
    });
}

/// Shows what Windows already knows, then looks again.
fn look_again() {
    std::thread::spawn(|| {
        read();
        wifi::scan();
        std::thread::sleep(Duration::from_secs(4));
        read();
    });
}

/// Joins, waits to see whether it worked, and says so if not.
fn join(network: Network, password: String) {
    change(|state| state.message = format!("Connecting to {}\u{2026}", network.name));
    std::thread::spawn(move || {
        let began = wifi::connect(&network, &password);
        let mut joined = false;
        for _ in 0..30 {
            if !began || joined {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            joined = wifi::list()
                .is_some_and(|l| l.iter().any(|n| n.connected && n.name == network.name));
        }
        // Settings saved just now with a wrong password would be used again
        // without asking.
        if !joined && network.profile.is_none() {
            wifi::forget(&network.name);
        }
        change(|state| {
            state.message = if joined {
                String::new()
            } else if network.profile.is_none() && !password.is_empty() {
                "Could not connect. Check the password.".into()
            } else {
                "Could not connect.".into()
            };
        });
        read();
    });
}

fn bars(signal: u32) -> &'static str {
    match signal {
        75.. => "\u{E701}",
        50.. => "\u{E874}",
        25.. => "\u{E873}",
        _ => "\u{E872}",
    }
}

struct Wifi {
    look: Look,
    top: usize,
    /// The network a password is being typed for, or whose Disconnect shows.
    open: Option<String>,
    password: String,
    peeking: bool,
    hits: Vec<(Area, usize)>,
}

impl Wifi {
    fn network(&self, name: &str) -> Option<Network> {
        let state = STATE.lock().ok()?;
        state
            .list
            .as_ref()?
            .iter()
            .find(|n| n.name == name)
            .cloned()
    }

    fn ready(&self) -> bool {
        (PASSWORD.0..=PASSWORD.1).contains(&self.password.chars().count())
    }

    /// The button under the open row.
    fn go(&mut self) -> After {
        let Some(network) = self.open.as_deref().and_then(|n| self.network(n)) else {
            return After::Stay;
        };
        if network.connected {
            std::thread::spawn(|| {
                wifi::disconnect();
                std::thread::sleep(Duration::from_secs(1));
                read();
            });
        } else if self.ready() {
            join(network, std::mem::take(&mut self.password));
        } else {
            return After::Stay;
        }
        self.open = None;
        self.password.clear();
        After::Stay
    }

    fn pick(&mut self, network: Network) -> After {
        if self.open.as_deref() == Some(network.name.as_str()) {
            self.open = None;
            return After::Stay;
        }
        self.password.clear();
        self.open = None;
        if network.connected {
            self.open = Some(network.name);
        } else if network.profile.is_some() || network.security == Security::Open {
            join(network, String::new());
        } else if network.security == Security::Other {
            dock::launch(Path::new("ms-settings:network-wifi"));
            return After::Close;
        } else {
            self.open = Some(network.name);
        }
        After::Stay
    }

    fn button(&mut self, canvas: &Canvas, at: Area, id: usize, text: &str, lit: bool) {
        self.hits.push((at, id));
        let (fill, ink) = if lit {
            (self.look.accent(), self.look.on_accent())
        } else {
            (self.look.ink(26), self.look.ink(170))
        };
        canvas.fill(at, self.look.corner(ui(7)), fill);
        canvas.text(at, text, WORDS, ui(11), ink);
    }
}

impl View for Wifi {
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
        canvas.words(row(ui(6), ui(HEAD - 6)), "Wi-Fi", WORDS, ui(15), ink);
        let Ok(state) = STATE.lock() else {
            return;
        };
        if let Some(on) = state.on {
            let track = Area {
                x: canvas.width - pad - ui(40),
                y: ui(15),
                w: ui(40),
                h: ui(20),
            };
            self.hits.push((track, SWITCH));
            let fill = if on { look.accent() } else { look.ink(60) };
            canvas.fill(track, ui(10), fill);
            let knob = Area {
                x: track.x + if on { ui(23) } else { ui(3) },
                y: track.y + ui(3),
                w: ui(14),
                h: ui(14),
            };
            canvas.fill(knob, ui(7), 0xFFFF_FFFF);
        }
        let body = row(ui(HEAD), ui(ROW * ROWS as i32));
        let found = state.list.as_deref().unwrap_or_default();
        let nothing = if !state.asked {
            Some("Looking\u{2026}")
        } else if state.on == Some(false) {
            Some("Wi-Fi is off.")
        } else if state.list.is_none() {
            Some("Windows will not list networks.")
        } else if found.is_empty() {
            Some("No networks in reach.")
        } else {
            None
        };
        if let Some(words) = nothing {
            canvas.text(body, words, WORDS, ui(12), look.ink(150));
        } else {
            self.top = self.top.min(found.len().saturating_sub(ROWS - 1));
            let mut y = body.y;
            for (n, network) in found.iter().enumerate().skip(self.top) {
                let open = self.open.as_deref() == Some(network.name.as_str());
                let tall = ui(ROW) * if open { 2 } else { 1 };
                if y + tall > body.y + body.h {
                    break;
                }
                let line = row(y, ui(ROW - 4));
                let id = NETWORK + n;
                self.hits.push((line, id));
                let lit = hover == Some(id) || open;
                canvas.fill(
                    line,
                    look.corner(ui(9)),
                    look.ink(if lit { 30 } else { 12 }),
                );
                let icon = Area { w: ui(38), ..line };
                let color = if network.connected {
                    look.accent()
                } else {
                    ink
                };
                canvas.text(icon, bars(network.signal), SYMBOLS, ui(16), color);
                let words = |y, h| Area {
                    x: line.x + ui(40),
                    y: line.y + y,
                    w: line.w - ui(70),
                    h,
                };
                let under = if network.connected {
                    "Connected"
                } else if network.profile.is_some() {
                    "Saved"
                } else if network.security == Security::Open {
                    "Open"
                } else {
                    "Password needed"
                };
                canvas.words(words(ui(3), ui(20)), &network.name, WORDS, ui(12), ink);
                canvas.words(words(ui(22), ui(16)), under, WORDS, ui(10), look.ink(150));
                if network.security != Security::Open {
                    let lock = Area {
                        x: line.x + line.w - ui(30),
                        w: ui(24),
                        ..line
                    };
                    canvas.text(lock, "\u{E72E}", SYMBOLS, ui(11), look.ink(140));
                }
                if open {
                    let below = Area {
                        x: line.x,
                        y: line.y + ui(ROW),
                        w: line.w,
                        h: ui(32),
                    };
                    if network.connected {
                        self.button(canvas, below, GO, "Disconnect", true);
                    } else {
                        let field = Area {
                            w: below.w - ui(84),
                            ..below
                        };
                        self.hits.push((field, FIELD));
                        canvas.fill(field, look.corner(ui(7)), look.ink(18));
                        canvas.outline(field, ui(7), look.accent());
                        let typed = if self.password.is_empty() {
                            "Type the password".to_owned()
                        } else if self.peeking {
                            format!("{}|", self.password)
                        } else {
                            format!("{}|", "\u{2022}".repeat(self.password.chars().count()))
                        };
                        let shade = if self.password.is_empty() { 130 } else { 240 };
                        let inside = Area {
                            x: field.x + ui(10),
                            w: field.w - ui(40),
                            ..field
                        };
                        canvas.words(inside, &typed, WORDS, ui(12), look.ink(shade));
                        let eye = Area {
                            x: field.x + field.w - ui(30),
                            w: ui(28),
                            ..field
                        };
                        self.hits.push((eye, PEEK));
                        let symbol = if self.peeking { "\u{ED1A}" } else { "\u{E7B3}" };
                        canvas.text(eye, symbol, SYMBOLS, ui(12), look.ink(190));
                        let go = Area {
                            x: below.x + below.w - ui(78),
                            w: ui(78),
                            ..below
                        };
                        let ready = self.ready();
                        self.button(canvas, go, GO, "Connect", ready);
                    }
                }
                y += tall;
            }
        }
        let status = row(ui(HEAD + ROW * ROWS as i32), ui(STATUS));
        canvas.words(status, &state.message, WORDS, ui(11), look.ink(190));
        let foot = row(canvas.height - ui(FOOT - 6), ui(32));
        self.hits.push((foot, SETTINGS));
        let lit = hover == Some(SETTINGS);
        canvas.fill(
            foot,
            look.corner(ui(8)),
            look.ink(if lit { 40 } else { 18 }),
        );
        canvas.text(foot, "More Wi-Fi settings", WORDS, ui(12), ink);
    }

    fn hits(&self) -> &[(Area, usize)] {
        &self.hits
    }

    fn choose(&mut self, id: usize, _x: i32) -> After {
        match id {
            SWITCH => {
                let mut wanted = None;
                change(|state| {
                    wanted = state.on.map(|on| !on);
                    state.on = wanted;
                    state.message.clear();
                });
                if let Some(on) = wanted {
                    std::thread::spawn(move || {
                        radios::set(radios::Kind::Wifi, on);
                        std::thread::sleep(Duration::from_secs(1));
                        look_again();
                    });
                }
                After::Stay
            }
            SETTINGS => {
                dock::launch(Path::new("ms-settings:network-wifi"));
                After::Close
            }
            GO => self.go(),
            PEEK => {
                self.peeking = !self.peeking;
                After::Stay
            }
            FIELD => After::Stay,
            _ => {
                let picked = STATE
                    .lock()
                    .ok()
                    .and_then(|s| s.list.as_ref()?.get(id - NETWORK).cloned());
                picked.map_or(After::Stay, |network| self.pick(network))
            }
        }
    }

    fn key(&mut self, key: u16) -> After {
        if key == VK_RETURN {
            return self.go();
        }
        After::Stay
    }

    fn typed(&mut self, letter: char) {
        if self.open.is_none() {
            return;
        }
        match letter {
            '\u{8}' => {
                self.password.pop();
            }
            // Ctrl+V.
            '\u{16}' => {
                let pasted = clipboard::text().unwrap_or_default();
                let room = PASSWORD.1.saturating_sub(self.password.chars().count());
                self.password
                    .extend(pasted.trim().chars().filter(|c| !c.is_control()).take(room));
            }
            letter if !letter.is_control() && self.password.chars().count() < PASSWORD.1 => {
                self.password.push(letter);
            }
            _ => {}
        }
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
    if panel::close(Kind::Wifi) {
        return;
    }
    if let Ok(mut state) = STATE.lock() {
        state.message.clear();
    }
    let view = Wifi {
        look,
        top: 0,
        open: None,
        password: String::new(),
        peeking: false,
        hits: Vec::new(),
    };
    let size = (ui(WIDE), ui(HEAD + ROW * ROWS as i32 + STATUS + FOOT));
    let (x, y) = place::popup(
        dock::edge(),
        dock::screen_size(),
        dock::clearance(),
        ui(8),
        dock::pill_at(),
        size,
    );
    panel::show(Kind::Wifi, Box::new(view), dock::rect_at(x, y, size));
    look_again();
}
