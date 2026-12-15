//! Hides Explorer's taskbar while Explorer keeps running, and puts it back.

use std::fs;
use std::io;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows_sys::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetShellWindow, IsWindowVisible, SW_HIDE, SW_SHOWNA,
    SetForegroundWindow, ShowWindow,
};

/// A key code no keyboard has.
const SILENT_KEY: u16 = 0xE8;

/// The main taskbar, then the one on every other monitor.
const CLASSES: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn windows() -> Vec<HWND> {
    let mut found = Vec::new();
    for class in CLASSES {
        let class = wide(class);
        let mut last: HWND = std::ptr::null_mut();
        loop {
            // SAFETY: the class name is null terminated; `last` is null or a previous result.
            last = unsafe {
                FindWindowExW(std::ptr::null_mut(), last, class.as_ptr(), std::ptr::null())
            };
            if last.is_null() {
                break;
            }
            found.push(last);
        }
    }
    found
}

fn appbar(message: u32, state: u32) -> usize {
    // SAFETY: APPBARDATA is plain data, and both messages only need the size and lParam.
    unsafe {
        let mut data: APPBARDATA = std::mem::zeroed();
        data.cbSize = size_of::<APPBARDATA>() as u32;
        if let Some(&main) = windows().first() {
            data.hWnd = main;
        }
        data.lParam = state as isize;
        SHAppBarMessage(message, &mut data)
    }
}

/// Where the user's own setting is kept while the taskbar is hidden, so that it
/// survives a crash, a forced shutdown or a power cut.
fn saved_path() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
    Ok(PathBuf::from(base).join("Tern").join("taskbar-state"))
}

/// Keeps the first value written: a second run must not record our own hidden state.
fn remember(path: &PathBuf, current: u32) -> io::Result<()> {
    if read(path).is_some() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, current.to_string())
}

fn read(path: &PathBuf) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Waits until Explorer has a taskbar, or gives up.
pub fn wait(limit: std::time::Duration) {
    let end = std::time::Instant::now() + limit;
    while windows().is_empty() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// Hides every taskbar and frees the screen space it used.
pub fn hide() -> io::Result<()> {
    remember(&saved_path()?, appbar(ABM_GETSTATE, 0) as u32)?;
    // Auto-hide is what releases the reserved strip; hiding the window alone leaves a gap.
    appbar(ABM_SETSTATE, ABS_AUTOHIDE);
    keep_hidden();
    Ok(())
}

/// Hides any taskbar that has come back. Returns how many had.
pub fn keep_hidden() -> usize {
    let mut reshown = 0;
    for window in windows() {
        // SAFETY: a stale handle makes these calls fail harmlessly.
        unsafe {
            // Hidden isn't enough: Tab from the desktop would still go into it.
            if IsWindowEnabled(window) != 0 {
                EnableWindow(window, 0);
            }
            if IsWindowVisible(window) != 0 {
                ShowWindow(window, SW_HIDE);
                reshown += 1;
            }
        }
    }
    reshown
}

/// Tab from the desktop, Win+T and Win+B still give the focus to the unseen
/// taskbar, where it would be stuck. This hands it back to the desktop.
pub fn pass_focus_on(ours: HWND) {
    // SAFETY: takes nothing, and a stale handle makes the calls fail harmlessly.
    unsafe {
        let front = GetForegroundWindow();
        if front != ours && windows().contains(&front) {
            // Windows only lets whoever sent the last input move the focus,
            // so send a key that does nothing first.
            crate::dock::send(&[(SILENT_KEY, true), (SILENT_KEY, false)]);
            SetForegroundWindow(GetShellWindow());
        }
    }
}

/// Puts back what `hide` changed. Safe to call when nothing was hidden.
pub fn restore() -> io::Result<()> {
    let path = saved_path()?;
    for window in windows() {
        // SAFETY: a stale handle makes these calls fail harmlessly.
        unsafe {
            EnableWindow(window, 1);
            ShowWindow(window, SW_SHOWNA);
        }
    }
    if let Some(state) = read(&path) {
        appbar(ABM_SETSTATE, state);
        fs::remove_file(&path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_run_keeps_the_users_original_setting() {
        let dir = std::env::temp_dir().join(format!("tern-taskbar-test-{}", std::process::id()));
        let path = dir.join("state");
        remember(&path, 2).unwrap();
        remember(&path, ABS_AUTOHIDE).unwrap();
        assert_eq!(read(&path), Some(2));
        fs::remove_dir_all(&dir).unwrap();
    }
}
