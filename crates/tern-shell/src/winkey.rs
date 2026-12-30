//! Tapping the Windows key opens the search instead of Start, so typing goes
//! there. Win+X opens the quick links menu and Win+Tab the dock's task view,
//! instead of Windows' own. Win+E, Win+D
//! and the rest are left alone.
//!
//! Keys this process sends itself carry `TAG` and are ignored here, so the
//! dock's own Start button still opens Start, and the keys sent to cancel Start
//! are not mistaken for a press.

use std::cell::Cell;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

/// Marks the keys this process sends (in `KEYBDINPUT.dwExtraInfo`). "TERN".
pub const TAG: usize = 0x5445_524E;

/// A key that does nothing. Pressed while Win is down, Windows does not open Start.
const NOTHING: u16 = 0xE8;
const X: u16 = b'X' as u16;
const TAB: u16 = VK_TAB;
const A: u16 = b'A' as u16;
const N: u16 = b'N' as u16;

/// What the hook has to remember between keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    /// Win went down and nothing else has been pressed since.
    alone: bool,
    /// The X of Win+X was taken and its release is still to come.
    menu_key: bool,
    /// The same for the Tab of Win+Tab.
    tasks_key: bool,
    /// The A or N of Win+A or Win+N, or 0.
    own_key: u16,
}

/// What to do with a key that came from the keyboard, not from this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Let it through unchanged.
    Pass,
    /// Win was tapped. Swallow its release and open search.
    Tap,
    /// Win+X. Swallow the X and open the quick links menu.
    Quick,
    /// Win+Tab. Swallow the Tab and show the task view.
    Tasks,
    /// Win+A or Win+N: the dock's own quick settings or notifications in place
    /// of Windows'. Swallow the letter.
    Own(u16),
    /// The rest of a Win+X that was already taken. Swallow it.
    Swallow,
}

/// Follows the keys. `win` says whether Win is down as the system sees it right
/// now, and `others` whether Ctrl, Alt or Shift is.
///
/// Nothing here depends on remembering Win's release. A release can go missing
/// (the lock screen takes it, for one), so each press of Win starts afresh
/// instead of trusting a flag left over from before. Auto-repeat only repeats
/// Win while nothing else is pressed, so a repeat leaves `alone` as it was.
pub fn follow(keys: &mut Keys, key: u16, down: bool, win: bool, others: bool) -> Action {
    if key == VK_LWIN || key == VK_RWIN {
        if down {
            keys.alone = true;
            return Action::Pass;
        }
        return if std::mem::take(&mut keys.alone) {
            Action::Tap
        } else {
            Action::Pass
        };
    }
    if key == X && !down && keys.menu_key {
        keys.menu_key = false;
        return Action::Swallow;
    }
    if key == X && down && win && !others {
        keys.alone = false;
        if keys.menu_key {
            return Action::Swallow;
        }
        keys.menu_key = true;
        return Action::Quick;
    }
    if key == TAB && !down && keys.tasks_key {
        keys.tasks_key = false;
        return Action::Swallow;
    }
    if key == TAB && down && win && !others {
        keys.alone = false;
        if keys.tasks_key {
            return Action::Swallow;
        }
        keys.tasks_key = true;
        return Action::Tasks;
    }
    if (key == A || key == N) && !down && keys.own_key == key {
        keys.own_key = 0;
        return Action::Swallow;
    }
    if (key == A || key == N) && down && win && !others {
        keys.alone = false;
        if keys.own_key == key {
            return Action::Swallow;
        }
        keys.own_key = key;
        return Action::Own(key);
    }
    if down {
        keys.alone = false;
    }
    Action::Pass
}

thread_local! {
    /// Only the hook's own thread touches this.
    static KEYS: Cell<Keys> = const { Cell::new(Keys { alone: false, menu_key: false, tasks_key: false, own_key: 0 }) };
}

/// Windows could not take the keys sent to replace a swallowed one (an elevated
/// window in front refuses them), so the key is let through after all.
fn refused(action: Action) {
    KEYS.with(|cell| {
        let mut keys = cell.get();
        refuse(&mut keys, action);
        cell.set(keys);
    });
}

/// Undoes what `follow` remembered for an action that did not go ahead.
fn refuse(keys: &mut Keys, action: Action) {
    match action {
        Action::Quick => keys.menu_key = false,
        Action::Tasks => keys.tasks_key = false,
        Action::Own(_) => keys.own_key = 0,
        _ => {}
    }
}

fn held(key: u16) -> bool {
    // SAFETY: reads the key state.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for a keyboard hook lparam points at this structure.
        let key = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo != TAG {
            let down = w == WM_KEYDOWN as WPARAM || w == WM_SYSKEYDOWN as WPARAM;
            let vk = key.vkCode as u16;
            let win = held(VK_LWIN) || held(VK_RWIN);
            let others = held(VK_CONTROL) || held(VK_MENU) || held(VK_SHIFT);
            let action = KEYS.with(|cell| {
                let mut keys = cell.get();
                let action = follow(&mut keys, vk, down, win, others);
                cell.set(keys);
                action
            });
            match action {
                Action::Pass => {}
                Action::Swallow => return 1,
                Action::Tap => {
                    // The release is swallowed, and the same release is sent
                    // behind a key that does nothing, so Windows sees Win, that
                    // key, then Win released.
                    let sent = crate::dock::send(&[(NOTHING, true), (NOTHING, false), (vk, false)]);
                    if sent == 3 {
                        // Starting a program here would stall every keystroke.
                        std::thread::spawn(crate::dock::search);
                        return 1;
                    }
                    refused(action);
                }
                Action::Quick => {
                    // Windows never sees Win+X, so the key that cancels Start
                    // goes in while Win is still down.
                    if crate::dock::send(&[(NOTHING, true), (NOTHING, false)]) == 2 {
                        std::thread::spawn(crate::quicklinks::from_start);
                        return 1;
                    }
                    refused(action);
                }
                Action::Own(letter) => {
                    let asked = if letter == A {
                        crate::dock::ask_for_quick
                    } else {
                        crate::dock::ask_for_notices
                    };
                    if crate::dock::send(&[(NOTHING, true), (NOTHING, false)]) == 2 && asked() {
                        return 1;
                    }
                    refused(action);
                }
                Action::Tasks => {
                    if crate::dock::send(&[(NOTHING, true), (NOTHING, false)]) == 2
                        && crate::dock::ask_for_tasks()
                    {
                        return 1;
                    }
                    refused(action);
                }
            }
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

    const E: u16 = b'E' as u16;
    const L: u16 = b'L' as u16;

    /// Plays keys in order; `win` is what the system reports for Win.
    fn play(keys: &mut Keys, steps: &[(u16, bool, bool)]) -> Vec<Action> {
        steps
            .iter()
            .map(|&(key, down, win)| follow(keys, key, down, win, false))
            .collect()
    }

    #[test]
    fn a_tap_of_win_opens_search() {
        let mut keys = Keys::default();
        assert_eq!(
            play(&mut keys, &[(VK_LWIN, true, true), (VK_LWIN, false, false)]),
            [Action::Pass, Action::Tap]
        );
    }

    #[test]
    fn win_with_another_key_is_not_a_tap() {
        let mut keys = Keys::default();
        assert_eq!(
            play(
                &mut keys,
                &[
                    (VK_LWIN, true, true),
                    (E, true, true),
                    (E, false, true),
                    (VK_LWIN, false, false),
                ]
            ),
            [Action::Pass, Action::Pass, Action::Pass, Action::Pass]
        );
    }

    #[test]
    fn repeats_while_held_are_still_one_tap() {
        let mut keys = Keys::default();
        let mut steps = vec![(VK_LWIN, true, true); 5];
        steps.push((VK_LWIN, false, false));
        let actions = play(&mut keys, &steps);
        assert_eq!(actions.last(), Some(&Action::Tap));
        assert_eq!(actions.iter().filter(|a| **a == Action::Tap).count(), 1);
    }

    #[test]
    fn a_missed_release_does_not_leave_win_stuck() {
        // Win+L: the lock screen takes the release, so the hook never sees it.
        let mut keys = Keys::default();
        play(
            &mut keys,
            &[(VK_LWIN, true, true), (L, true, true), (L, false, false)],
        );
        // After unlocking, the next tap must still open search.
        assert_eq!(
            play(&mut keys, &[(VK_LWIN, true, true), (VK_LWIN, false, false)]),
            [Action::Pass, Action::Tap]
        );
    }

    #[test]
    fn a_missed_release_does_not_make_the_next_tap_a_start_menu() {
        // Win held, its release missed, then pressed again: a fresh tap.
        let mut keys = Keys::default();
        play(&mut keys, &[(VK_LWIN, true, true), (E, true, true)]);
        assert_eq!(
            play(&mut keys, &[(VK_RWIN, true, true), (VK_RWIN, false, false)]),
            [Action::Pass, Action::Tap]
        );
    }

    #[test]
    fn win_x_is_taken_once_and_its_release_too() {
        let mut keys = Keys::default();
        assert_eq!(
            play(
                &mut keys,
                &[
                    (VK_LWIN, true, true),
                    (X, true, true),
                    (X, true, true),
                    (X, false, true),
                    (VK_LWIN, false, false),
                ]
            ),
            [
                Action::Pass,
                Action::Quick,
                Action::Swallow,
                Action::Swallow,
                Action::Pass,
            ]
        );
        assert!(!keys.menu_key);
    }

    #[test]
    fn x_without_win_is_just_a_key() {
        let mut keys = Keys::default();
        assert_eq!(
            play(&mut keys, &[(X, true, false), (X, false, false)]),
            [Action::Pass, Action::Pass]
        );
    }

    #[test]
    fn a_stale_win_state_does_not_take_x() {
        // Win's release was missed and the system says it is up: X is just X.
        let mut keys = Keys::default();
        play(&mut keys, &[(VK_LWIN, true, true), (L, true, true)]);
        assert_eq!(play(&mut keys, &[(X, true, false)]), [Action::Pass]);
    }

    #[test]
    fn ctrl_alt_or_shift_with_win_and_x_is_left_to_windows() {
        let mut keys = Keys::default();
        assert_eq!(follow(&mut keys, VK_LWIN, true, true, false), Action::Pass);
        assert_eq!(follow(&mut keys, X, true, true, true), Action::Pass);
        assert_eq!(follow(&mut keys, X, false, true, true), Action::Pass);
    }

    #[test]
    fn a_key_sent_by_another_program_ends_a_tap() {
        // Another program's own key (such as Tern's Win+E mask) after Win.
        let mut keys = Keys::default();
        play(&mut keys, &[(VK_LWIN, true, true), (0xE8, true, true)]);
        assert_eq!(play(&mut keys, &[(VK_LWIN, false, false)]), [Action::Pass]);
    }

    #[test]
    fn a_refused_quick_menu_lets_the_x_release_through() {
        // Windows refused the key that cancels Start, so the X goes to Windows
        // after all: its release must not be swallowed on its own.
        let mut keys = Keys::default();
        assert_eq!(
            play(&mut keys, &[(VK_LWIN, true, true), (X, true, true)]),
            [Action::Pass, Action::Quick]
        );
        refuse(&mut keys, Action::Quick);
        assert_eq!(play(&mut keys, &[(X, false, true)]), [Action::Pass]);
    }

    #[test]
    fn win_tab_is_taken_and_tab_alone_is_not() {
        let mut keys = Keys::default();
        assert_eq!(
            play(
                &mut keys,
                &[
                    (VK_LWIN, true, true),
                    (TAB, true, true),
                    (TAB, false, true),
                    (VK_LWIN, false, false),
                    (TAB, true, false),
                ]
            ),
            [
                Action::Pass,
                Action::Tasks,
                Action::Swallow,
                Action::Pass,
                Action::Pass,
            ]
        );
    }

    #[test]
    fn win_a_and_win_n_open_the_docks_own_panels() {
        let mut keys = Keys::default();
        assert_eq!(
            play(
                &mut keys,
                &[
                    (VK_LWIN, true, true),
                    (N, true, true),
                    (N, false, true),
                    (A, true, true),
                    (A, false, true),
                    (VK_LWIN, false, false),
                    (A, true, false),
                ]
            ),
            [
                Action::Pass,
                Action::Own(N),
                Action::Swallow,
                Action::Own(A),
                Action::Swallow,
                Action::Pass,
                Action::Pass,
            ]
        );
    }

    #[test]
    fn the_next_tap_works_after_a_tap() {
        let mut keys = Keys::default();
        assert_eq!(
            play(&mut keys, &[(VK_LWIN, true, true), (VK_LWIN, false, false)]),
            [Action::Pass, Action::Tap]
        );
        assert_eq!(
            play(&mut keys, &[(VK_LWIN, true, true), (VK_LWIN, false, false)]),
            [Action::Pass, Action::Tap]
        );
    }
}
