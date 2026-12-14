//! Automatic checks: launch something and see whether a real window appears.

use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumWindows, FindWindowW, GetWindowTextW, IDI_APPLICATION,
    IsWindowVisible, LoadIconW, PostMessageW, WM_CLOSE,
};
use windows_sys::core::BOOL;

pub struct Outcome {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

enum Launch {
    Uri(&'static str),
    Exe(&'static str),
}

/// Titles assume an English Windows; the report lists what did appear either way.
const APPS: [(&str, Launch, &str); 4] = [
    (
        "Character Map (classic app)",
        Launch::Exe("charmap.exe"),
        "Character Map",
    ),
    ("Notepad", Launch::Exe("notepad.exe"), "Notepad"),
    (
        "Calculator (Store app)",
        Launch::Uri("calculator:"),
        "Calculator",
    ),
    ("Settings", Launch::Uri("ms-settings:"), "Settings"),
];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn collect(window: HWND, out: LPARAM) -> BOOL {
    // SAFETY: `out` is the Vec passed to EnumWindows below, alive for the whole call.
    let found = unsafe { &mut *(out as *mut Vec<(isize, String)>) };
    let mut cloaked = 0u32;
    let mut title = [0u16; 256];
    // SAFETY: `window` comes from EnumWindows and every buffer is passed with its size.
    let len = unsafe {
        DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
        if IsWindowVisible(window) == 0 || cloaked != 0 {
            return 1;
        }
        GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32)
    };
    if len > 0 {
        let title = String::from_utf16_lossy(&title[..len as usize]);
        found.push((window as isize, title));
    }
    1
}

/// Titled windows the user can actually see.
fn windows() -> Vec<(isize, String)> {
    let mut found: Vec<(isize, String)> = Vec::new();
    // SAFETY: the callback only touches the Vec behind this pointer, during this call.
    unsafe { EnumWindows(Some(collect), (&raw mut found) as LPARAM) };
    found
}

fn launch_and_watch(name: &'static str, launch: &Launch, expect: &str) -> Outcome {
    let before = windows();
    let started = match launch {
        Launch::Uri(uri) => open::that_detached(uri),
        Launch::Exe(exe) => Command::new(exe).spawn().map(drop),
    };
    if let Err(err) = started {
        return Outcome {
            name,
            ok: false,
            detail: format!("would not start: {err}"),
        };
    }
    let clock = Instant::now();
    let mut new = Vec::new();
    while clock.elapsed() < Duration::from_secs(12) {
        sleep(Duration::from_millis(250));
        new = windows();
        new.retain(|w| !before.iter().any(|b| b.0 == w.0));
        if let Some((window, _)) = new.iter().find(|w| w.1.contains(expect)) {
            let detail = format!("window after {:.1} s", clock.elapsed().as_secs_f32());
            // SAFETY: posting to a handle that may have closed is harmless.
            unsafe { PostMessageW(*window as HWND, WM_CLOSE, 0, 0) };
            return Outcome {
                name,
                ok: true,
                detail,
            };
        }
    }
    let seen: Vec<_> = new.into_iter().map(|w| w.1).collect();
    let detail = format!("no window after 12 s (other new windows: {seen:?})");
    Outcome {
        name,
        ok: false,
        detail,
    }
}

fn explorer_taskbar() -> Outcome {
    let class = wide("Shell_TrayWnd");
    // SAFETY: the class name is null terminated.
    let found = unsafe { !FindWindowW(class.as_ptr(), std::ptr::null()).is_null() };
    let detail = if found {
        "Explorer taskbar is running"
    } else {
        "no taskbar"
    };
    Outcome {
        name: "Windows taskbar present",
        ok: found,
        detail: detail.into(),
    }
}

fn tray_icon() -> Outcome {
    let class = wide("STATIC");
    // SAFETY: a hidden window of a built-in class, destroyed before returning; the
    // icon data is zeroed and then filled with a valid size, owner and icon.
    let ok = unsafe {
        let null = std::ptr::null_mut();
        let owner = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null,
            null,
            null,
            std::ptr::null(),
        );
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = owner;
        data.uID = 1;
        data.uFlags = NIF_ICON;
        data.hIcon = LoadIconW(null, IDI_APPLICATION);
        let added = Shell_NotifyIconW(NIM_ADD, &data) != 0;
        if added {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
        DestroyWindow(owner);
        added
    };
    let detail = if ok {
        "icon accepted"
    } else {
        "nothing is hosting tray icons"
    };
    Outcome {
        name: "Tray icons for other apps",
        ok,
        detail: detail.into(),
    }
}

/// Runs every check, reporting each as it finishes.
pub fn run_all(mut report: impl FnMut(Outcome)) {
    report(explorer_taskbar());
    report(tray_icon());
    for (name, launch, expect) in &APPS {
        report(launch_and_watch(name, launch, expect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_window_that_appears_and_one_that_never_does() {
        let shown = launch_and_watch("charmap", &Launch::Exe("charmap.exe"), "Character Map");
        assert!(shown.ok, "{}", shown.detail);
        let missing = launch_and_watch("nothing", &Launch::Exe("whoami.exe"), "No Such Window");
        assert!(!missing.ok);
    }
}
