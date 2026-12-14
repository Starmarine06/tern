//! Tapping the Windows key opens the search instead of Start, so typing goes
//! there. Win+E, Win+D and the rest are left alone, and so are key presses made
//! by programs, which is how the dock's own Start button still opens Start.

use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    SetWindowsHookExW, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

/// A key that does nothing. Pressed before Win comes up, it stops Start opening.
const NOTHING: u16 = 0xE8;

/// Set while Win is held with no other key pressed since.
static ALONE: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);

/// Follows the keys. True when a tap of Win has just finished.
fn tapped(key: u16, down: bool, alone: &AtomicBool, held: &AtomicBool) -> bool {
    let windows = key == VK_LWIN || key == VK_RWIN;
    if !windows {
        if down {
            alone.store(false, Ordering::Relaxed);
        }
        return false;
    }
    if down {
        // Holding it repeats; only the first press counts.
        if !held.swap(true, Ordering::Relaxed) {
            alone.store(true, Ordering::Relaxed);
        }
        return false;
    }
    held.store(false, Ordering::Relaxed);
    alone.swap(false, Ordering::Relaxed)
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for a keyboard hook lparam points at this structure.
        let key = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        let down = w == WM_KEYDOWN as WPARAM || w == WM_SYSKEYDOWN as WPARAM;
        if key.flags & LLKHF_INJECTED == 0 && tapped(key.vkCode as u16, down, &ALONE, &HELD) {
            // Swallow the release and send our own behind the empty key, so
            // Windows sees them in that order.
            crate::dock::send(&[
                (NOTHING, true),
                (NOTHING, false),
                (key.vkCode as u16, false),
            ]);
            // Starting a program here would stall every keystroke.
            std::thread::spawn(crate::dock::search);
            return 1;
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w, l) }
}

/// Watches the keyboard until the program ends.
pub fn start() {
    std::thread::spawn(|| {
        // SAFETY: the callback fits a low level keyboard hook, which is called
        // through this thread's message loop.
        unsafe {
            let installed = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), std::ptr::null_mut(), 0);
            if installed.is_null() {
                eprintln!("the Windows key could not be caught");
                return;
            }
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_tap_of_the_windows_key_counts() {
        let (alone, held) = (AtomicBool::new(false), AtomicBool::new(false));
        let key = |code, down| tapped(code, down, &alone, &held);
        assert!(!key(VK_LWIN, true));
        assert!(key(VK_LWIN, false));
        // Win+E, also when Win repeats while held.
        key(VK_LWIN, true);
        key(u16::from(b'E'), true);
        key(u16::from(b'E'), false);
        key(VK_LWIN, true);
        assert!(!key(VK_LWIN, false));
    }
}
