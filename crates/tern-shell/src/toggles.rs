//! The quick settings that need no help from Windows' Settings: a warm screen
//! for the night, dark mode, keeping the PC awake and the power mode.

use std::ptr::null_mut;

use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows_sys::core::GUID;

use crate::tray;

type Ramp = [[u16; 256]; 3];

/// How much of red, green and blue the night light lets through.
const WARM: [u32; 3] = [100, 88, 70];

fn ramp(share: [u32; 3]) -> Ramp {
    share.map(|percent| std::array::from_fn(|n| (n as u32 * 257 * percent / 100) as u16))
}

/// Works on the screen as a whole; `act` gets its device context.
fn on_screen(act: impl FnOnce(windows_sys::Win32::Graphics::Gdi::HDC) -> bool) -> bool {
    // SAFETY: the screen's context is released once used.
    unsafe {
        let screen = GetDC(null_mut());
        let done = act(screen);
        ReleaseDC(null_mut(), screen);
        done
    }
}

pub fn night() -> bool {
    let mut held: Ramp = [[0; 256]; 3];
    on_screen(|screen| {
        // SAFETY: room for the three ramps.
        unsafe { GetDeviceGammaRamp(screen, held.as_mut_ptr().cast()) != 0 }
    }) && u32::from(held[2][255]) * 10 < u32::from(held[0][255]) * 9
}

/// False if the screen would not take it, as some do not in HDR.
pub fn set_night(on: bool) -> bool {
    let wanted = ramp(if on { WARM } else { [100; 3] });
    on_screen(|screen| {
        // SAFETY: three whole ramps.
        unsafe { SetDeviceGammaRamp(screen, wanted.as_ptr().cast()) != 0 }
    })
}

const THEMES: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

pub fn dark() -> bool {
    let (key, name) = (tray::wide(THEMES), tray::wide("AppsUseLightTheme"));
    let (mut light, mut size) = (1u32, 4u32);
    // SAFETY: a number and its size, with both names null terminated.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut light).cast(),
            &mut size,
        );
    }
    light == 0
}

/// For programs and for Windows itself, then tells what is running.
pub fn set_dark(on: bool) {
    let key = tray::wide(THEMES);
    let light = u32::from(!on);
    for name in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
        let name = tray::wide(name);
        // SAFETY: a number and its size, with both names null terminated.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_DWORD,
                (&raw const light).cast(),
                4,
            );
        }
    }
    // A program that is stuck must not hold up the dock.
    std::thread::spawn(|| {
        let what = tray::wide("ImmersiveColorSet");
        // SAFETY: the string outlives the call, which waits.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                what.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                200,
                null_mut(),
            );
        }
    });
}

thread_local! {
    /// The request lives as long as the thread that made it: the dock's.
    static AWAKE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn awake() -> bool {
    AWAKE.get()
}

pub fn set_awake(on: bool) {
    let mut state = ES_CONTINUOUS;
    if on {
        state |= ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED;
    }
    // SAFETY: only flags.
    unsafe { SetThreadExecutionState(state) };
    AWAKE.set(on);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Saving,
    Balanced,
    Fast,
}

impl Power {
    pub fn name(self) -> &'static str {
        match self {
            Self::Saving => "Efficiency",
            Self::Balanced => "Balanced",
            Self::Fast => "Performance",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Saving => Self::Balanced,
            Self::Balanced => Self::Fast,
            Self::Fast => Self::Saving,
        }
    }

    fn scheme(self) -> GUID {
        GUID::from_u128(match self {
            Self::Saving => 0x961cc777_2547_4f9d_8174_7d86181b8a7a,
            Self::Balanced => 0,
            Self::Fast => 0xded574b5_45a0_4f42_8737_46345c09c238,
        })
    }
}

// What the slider in Windows' battery flyout uses.
#[link(name = "powrprof", kind = "raw-dylib")]
unsafe extern "system" {
    fn PowerGetEffectiveOverlayScheme(scheme: *mut GUID) -> u32;
    fn PowerSetActiveOverlayScheme(scheme: *const GUID) -> u32;
}

pub fn power() -> Power {
    let mut now = Power::Balanced.scheme();
    // SAFETY: room for one id.
    unsafe { PowerGetEffectiveOverlayScheme(&mut now) };
    [Power::Saving, Power::Fast]
        .into_iter()
        .find(|p| p.scheme().data1 == now.data1)
        .unwrap_or(Power::Balanced)
}

pub fn set_power(mode: Power) -> bool {
    // SAFETY: one id.
    unsafe { PowerSetActiveOverlayScheme(&mode.scheme()) == 0 }
}

/// Turns the display off until the mouse or a key is touched.
pub fn screen_off() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
    };
    // SAFETY: a system command with no pointers.
    unsafe { PostMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_takes_blue_and_leaves_red() {
        let warm = ramp(WARM);
        assert_eq!((warm[0][255], warm[2][0]), (65535, 0));
        assert!(warm[2][255] < warm[1][255] && warm[1][255] < warm[0][255]);
        assert_eq!(ramp([100; 3])[1][128], 128 * 257);
    }
}
