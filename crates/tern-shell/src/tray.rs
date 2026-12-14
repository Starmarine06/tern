//! Prototype: see the notification area icons other programs send.
//!
//! `Shell_NotifyIcon` hands its data to the first window of class
//! `Shell_TrayWnd`. We put one of our own in front, note what arrives, and pass
//! every message on to Explorer's, so its tray stays complete. If this process
//! dies the window goes with it and programs find Explorer's again. The icons
//! are drawn by `strip`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CopyIcon, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW,
    FindWindowExW, GetWindowThreadProcessId, HICON, HWND_BOTTOM, HWND_BROADCAST, HWND_TOPMOST,
    IsWindow, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, RegisterWindowMessageW,
    SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SendNotifyMessageW, SetWindowPos, WM_COPYDATA, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::strip;

const CLASS: &str = "Shell_TrayWnd";
/// Marks a `WM_COPYDATA` as coming from `Shell_NotifyIcon`.
const NOTIFY_ICON: usize = 1;
/// The same for `Shell_NotifyIconGetRect`.
const ICON_PLACE: usize = 3;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Update {
    /// NIM_ADD, NIM_MODIFY, NIM_DELETE and so on.
    pub message: u32,
    pub window: u32,
    pub id: u32,
    pub flags: u32,
    pub callback: u32,
    pub icon: u32,
    pub tip: String,
    /// NIS_HIDDEN and NIS_SHAREDICON, and which of them this update sets.
    pub state: u32,
    pub mask: u32,
    /// How the program wants clicks described. Only NIM_SETVERSION sets it.
    pub version: u32,
}

/// Reads the block `Shell_NotifyIcon` sends. Its handles are 32 bits wide
/// whatever the sender is, and older programs send a shorter block.
pub fn parse(data: &[u8]) -> Option<Update> {
    let word = |at: usize| {
        let bytes = data.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let tip: Vec<u16> = data
        .get(32..)
        .unwrap_or_default()
        .as_chunks::<2>()
        .0
        .iter()
        .take(128)
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|&c| c != 0)
        .collect();
    Some(Update {
        message: word(4)?,
        window: word(12)?,
        id: word(16)?,
        flags: word(20)?,
        callback: word(24).unwrap_or(0),
        icon: word(28).unwrap_or(0),
        tip: String::from_utf16_lossy(&tip),
        state: word(288).unwrap_or(0),
        mask: word(292).unwrap_or(0),
        version: word(808).unwrap_or(0),
    })
}

/// The icons seen so far, by the window and number that own them.
pub type Icons = BTreeMap<(u32, u32), Update>;

/// Applies one update, keeping what a partial change leaves out.
pub fn apply(icons: &mut Icons, update: Update) {
    const DELETE: u32 = 2;
    const SET_VERSION: u32 = 4;
    const CALLBACK: u32 = 0x1;
    const ICON: u32 = 0x2;
    const TIP: u32 = 0x4;
    const STATE: u32 = 0x8;
    let key = (update.window, update.id);
    match update.message {
        DELETE => {
            icons.remove(&key);
        }
        SET_VERSION => {
            if let Some(held) = icons.get_mut(&key) {
                held.version = update.version;
            }
        }
        _ => {
            let held = icons.entry(key).or_insert_with(|| Update {
                state: 0,
                version: 0,
                ..update.clone()
            });
            if update.flags & STATE != 0 {
                held.state = (held.state & !update.mask) | (update.state & update.mask);
            }
            if update.flags & CALLBACK != 0 {
                held.callback = update.callback;
            }
            if update.flags & ICON != 0 {
                held.icon = update.icon;
            }
            if update.flags & TIP != 0 {
                held.tip = update.tip;
            }
        }
    }
}

#[derive(Default)]
pub struct Seen {
    pub icons: Icons,
    /// Our own copy of each picture: a program may destroy its icon once sent.
    pub pictures: HashMap<(u32, u32), isize>,
    updates: usize,
    lost: usize,
    /// Set when the strip needs drawing again.
    pub changed: bool,
}

impl Seen {
    fn take(&mut self, update: Update) {
        let key = (update.window, update.id);
        let fresh = update.flags & 0x2 != 0 && update.message < 2;
        // Handles are 32 bits wide in the block and sign extended to use.
        // SAFETY: a stale or zero handle only makes the copy fail.
        let copy = fresh.then(|| unsafe { CopyIcon(update.icon as i32 as isize as HICON) });
        self.updates += 1;
        apply(&mut self.icons, update);
        if let Some(copy) = copy {
            self.keep(key, copy as isize);
        }
        if !self.icons.contains_key(&key) {
            self.keep(key, 0);
        }
        self.changed = true;
    }

    fn keep(&mut self, key: (u32, u32), picture: isize) {
        let old = match picture {
            0 => self.pictures.remove(&key),
            _ => self.pictures.insert(key, picture),
        };
        if let Some(old) = old {
            // SAFETY: a copy we made and are no longer drawing.
            unsafe { DestroyIcon(old as HICON) };
        }
    }

    /// Forgets icons whose program ended without removing them.
    pub fn prune(&mut self) {
        let gone: Vec<(u32, u32)> = self
            .icons
            .keys()
            // SAFETY: any value may be asked about.
            .filter(|key| unsafe { IsWindow(window_of(key.0)) } == 0)
            .copied()
            .collect();
        for key in gone {
            self.icons.remove(&key);
            self.keep(key, 0);
            self.changed = true;
        }
    }
}

thread_local! {
    pub static SEEN: RefCell<Seen> = RefCell::default();
}

thread_local! {
    static ANCHOR: Cell<Option<RECT>> = const { Cell::new(None) };
}

/// Where programs are told their tray icons are, or `None` to let Explorer say.
pub fn set_anchor(place: Option<RECT>) {
    ANCHOR.set(place);
}

/// Answers a question about an icon's place: the first asks for its top left corner,
/// the second for its size. Many programs ignore clicks when this fails.
fn place_of(data: &[u8], anchor: RECT) -> Option<LRESULT> {
    let corner = match u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) {
        1 => (anchor.left, anchor.top),
        2 => (anchor.right - anchor.left, anchor.bottom - anchor.top),
        _ => return None,
    };
    let packed = (corner.0 as u32 & 0xffff) | (corner.1 as u32 & 0xffff) << 16;
    Some(packed as i32 as LRESULT)
}

pub fn window_of(handle: u32) -> HWND {
    handle as i32 as isize as HWND
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Explorer's tray window: the one of that class that isn't ours.
fn explorers(ours: HWND) -> Option<HWND> {
    let class = wide(CLASS);
    let mut after = null_mut();
    loop {
        // SAFETY: the class name is null terminated.
        after = unsafe { FindWindowExW(null_mut(), after, class.as_ptr(), null()) };
        if after.is_null() {
            return None;
        }
        if after != ours {
            return Some(after);
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message != WM_COPYDATA {
        // SAFETY: passed on as received.
        return unsafe { DefWindowProcW(window, message, w, l) };
    }
    // SAFETY: for WM_COPYDATA the system gives a valid block for this call.
    let copy = unsafe { &*(l as *const COPYDATASTRUCT) };
    if copy.dwData == NOTIFY_ICON && !copy.lpData.is_null() {
        // SAFETY: the system copied `cbData` bytes into our process.
        let data =
            unsafe { std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize) };
        if let Some(update) = parse(data) {
            SEEN.with_borrow_mut(|seen| seen.take(update));
        }
    }
    if copy.dwData == ICON_PLACE
        && !copy.lpData.is_null()
        && let Some(anchor) = ANCHOR.get()
    {
        // SAFETY: the system copied `cbData` bytes into our process.
        let data =
            unsafe { std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize) };
        if let Some(answer) = place_of(data, anchor) {
            return answer;
        }
    }
    let mut answer = 0usize;
    let sent = explorers(window).is_some_and(|real| {
        // SAFETY: the block stays valid while we are inside this message.
        unsafe {
            SendMessageTimeoutW(real, message, w, l, SMTO_ABORTIFHUNG, 2000, &mut answer) != 0
        }
    });
    if !sent {
        SEEN.with_borrow_mut(|seen| seen.lost += 1);
    }
    answer as LRESULT
}

/// The file name of the program that owns a window.
pub fn program(window: u32) -> String {
    let mut pid = 0;
    let mut path = [0u16; 260];
    let mut len = path.len() as u32;
    // SAFETY: the buffer's length is passed and updated; the handle is closed.
    unsafe {
        GetWindowThreadProcessId(window_of(window), &mut pid);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return "?".into();
        }
        let found = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        if !found {
            return "?".into();
        }
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    path.rsplit('\\').next().unwrap_or_default().to_string()
}

/// Puts our tray window in front of Explorer's. It is never shown.
pub fn open() -> io::Result<HWND> {
    let class = wide(CLASS);
    // SAFETY: the class name is copied on registration, and the procedure matches.
    let window = unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.lpfnWndProc = Some(procedure);
        kind.lpszClassName = class.as_ptr();
        if RegisterClassW(&kind) == 0 {
            return Err(io::Error::last_os_error());
        }
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(window)
}

/// Puts our tray window back in front.
pub fn raise(window: HWND) {
    let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: a stale handle makes this fail harmlessly.
    unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, keep) };
}

/// Puts Explorer's tray window in front of ours for the moment.
pub fn lower(window: HWND) {
    let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: a stale handle makes this fail harmlessly.
    unsafe { SetWindowPos(window, HWND_BOTTOM, 0, 0, 0, 0, keep) };
}

/// Handles whatever is waiting for this thread's windows.
pub fn pump() {
    // SAFETY: an ordinary message loop on the thread that made the windows.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&message);
        }
    }
}

/// Shows the icons for `seconds`, or until Esc, then lists what was seen.
pub fn watch(seconds: u64) -> io::Result<()> {
    strip::sharp_text();
    let window = open()?;
    let strip = strip::open()?;
    let announce = wide("TaskbarCreated");
    // Programs add their icons again when told a taskbar has appeared.
    // SAFETY: a null terminated message name.
    unsafe {
        SendNotifyMessageW(
            HWND_BROADCAST,
            RegisterWindowMessageW(announce.as_ptr()),
            0,
            0,
        );
    }
    println!("Showing the tray icons for {seconds} s. Click the strip and press Esc to stop.");
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut raised = Instant::now() - Duration::from_secs(1);
    // SAFETY: the strip made above; Esc destroys it.
    while Instant::now() < end && unsafe { IsWindow(strip) } != 0 {
        // Explorer raises its own now and then; stay in front of it.
        if raised.elapsed() > Duration::from_millis(100) {
            raised = Instant::now();
            raise(window);
            SEEN.with_borrow_mut(Seen::prune);
        }
        pump();
        if SEEN.with_borrow_mut(|seen| std::mem::take(&mut seen.changed)) {
            strip::arrange(strip);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: the windows made above; destroying one already gone does nothing.
    unsafe {
        DestroyWindow(strip);
        DestroyWindow(window);
    }
    SEEN.with_borrow(|seen| {
        println!(
            "{} icons from {} messages, {} not passed on",
            seen.icons.len(),
            seen.updates,
            seen.lost
        );
        for icon in seen.icons.values() {
            println!(
                "  {:<28} {:<6} image {} click {}  {}",
                program(icon.window),
                icon.id,
                if icon.icon != 0 { "yes" } else { "no " },
                if icon.callback != 0 { "yes" } else { "no " },
                icon.tip.replace(['\r', '\n'], " "),
            );
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(message: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut data = vec![0u8; 32 + 256];
        for (at, value) in [
            (4, message),
            (12, 7),
            (16, 3),
            (20, flags),
            (24, 1024),
            (28, 55),
        ] {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (i, unit) in tip.encode_utf16().enumerate() {
            data[32 + i * 2..34 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        data
    }

    #[test]
    fn reads_and_merges_updates() {
        let mut icons = Icons::new();
        apply(&mut icons, parse(&block(0, 0x7, "Sync: idle")).unwrap());
        // A later change of text alone keeps the picture and click message.
        let mut change = parse(&block(1, 0x4, "Sync: busy")).unwrap();
        (change.icon, change.callback) = (0, 0);
        apply(&mut icons, change);
        let held = &icons[&(7, 3)];
        assert_eq!(
            (held.tip.as_str(), held.icon, held.callback),
            ("Sync: busy", 55, 1024)
        );
        apply(&mut icons, parse(&block(2, 0, "")).unwrap());
        assert!(icons.is_empty());
        // Too short to mean anything.
        assert!(parse(&[0; 10]).is_none());
    }
}
