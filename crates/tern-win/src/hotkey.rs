//! A small background listener that gives Win+E to Tern. Explorer claims that
//! shortcut for itself, so it can only be caught before Explorer sees it.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_E, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CallNextHookEx, DispatchMessageW, KBDLLHOOKSTRUCT, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SetForegroundWindow,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};
use windows::core::{PCWSTR, w};

const RUNNING: PCWSTR = w!("Local\\TernHotkey");
const STOP: PCWSTR = w!("Local\\TernHotkeyStop");

static EXE: OnceLock<PathBuf> = OnceLock::new();
/// Set while an E we swallowed is still held.
static HELD: AtomicBool = AtomicBool::new(false);

fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads the key state.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Windows opens Start if Win goes down and up with nothing between. Since the E
/// is swallowed, a key that does nothing is sent in its place.
fn mask() {
    let press = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0xE8),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    // SAFETY: two well formed keyboard inputs.
    unsafe {
        SendInput(
            &[press(KEYBD_EVENT_FLAGS(0)), press(KEYEVENTF_KEYUP)],
            size_of::<INPUT>() as i32,
        )
    };
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for a keyboard hook lparam points at this structure.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let message = wparam.0 as u32;
        if key.vkCode == u32::from(VK_E.0) {
            let pressed = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
            let released = message == WM_KEYUP || message == WM_SYSKEYUP;
            let chord = (down(VK_LWIN) || down(VK_RWIN))
                && !down(VK_CONTROL)
                && !down(VK_MENU)
                && !down(VK_SHIFT);
            if pressed && chord {
                if !HELD.swap(true, Ordering::Relaxed) {
                    mask();
                    // Starting a program here would stall every keystroke.
                    std::thread::spawn(|| {
                        if let Some(exe) = EXE.get() {
                            // There is nowhere to report this from a hook.
                            if let Ok(child) = Command::new(exe).spawn() {
                                // Or the window opens behind the one in front.
                                // SAFETY: names the process just started.
                                let _ = unsafe { AllowSetForegroundWindow(child.id()) };
                            }
                        }
                    });
                }
                return LRESULT(1);
            }
            if released && HELD.swap(false, Ordering::Relaxed) {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Brings a window that has just opened to the front. Windows only lets the
/// program that last received input do that, so a key that does nothing is sent
/// first.
pub fn take_focus(window: isize) {
    if window == 0 {
        return;
    }
    mask();
    // SAFETY: a handle to our own window; a stale one is refused.
    let _ = unsafe { SetForegroundWindow(HWND(window as *mut _)) };
}

/// Runs until `stop` is called. Returns at once if a listener is already running.
pub fn listen(exe: PathBuf) -> windows::core::Result<()> {
    // SAFETY: constant names; the handles live as long as the process.
    let stop = unsafe {
        CreateMutexW(None, false, RUNNING)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        CreateEventW(None, true, false, STOP)?
    };
    let _ = EXE.set(exe);
    // SAFETY: the callback has the signature a low level keyboard hook needs.
    let installed = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0)? };
    let mut message = MSG::default();
    loop {
        // SAFETY: hooks are delivered through this thread's message queue.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            let woke = MsgWaitForMultipleObjects(Some(&[stop]), false, u32::MAX, QS_ALLINPUT);
            if woke == WAIT_OBJECT_0 {
                break;
            }
        }
    }
    // SAFETY: the hook installed above.
    unsafe { UnhookWindowsHookEx(installed) }
}

/// Asks a running listener to quit.
pub fn stop() {
    // SAFETY: a constant name; nothing happens if there is no listener.
    unsafe {
        if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, STOP) {
            let _ = SetEvent(event);
        }
    }
}
