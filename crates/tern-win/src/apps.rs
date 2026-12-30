//! What a taskbar needs to know about programs: the open windows, the pins of
//! the user's own taskbar, and the speaker.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreForWindow, SHGetPropertyStoreFromParsingName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SW_MINIMIZE,
    SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::wide;

/// A window that belongs on a taskbar.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub handle: isize,
    pub title: String,
    /// The identity Windows groups it under, when it has one.
    pub id: Option<String>,
    pub exe: PathBuf,
}

/// A shortcut pinned to the user's taskbar.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    pub name: String,
    pub link: PathBuf,
    pub id: Option<String>,
    pub target: PathBuf,
}

impl Pin {
    /// Whether a window is this program's.
    pub fn owns(&self, window: &Window) -> bool {
        let same = |a: &Path, b: &Path| {
            !a.as_os_str().is_empty() && a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        };
        match (&self.id, &window.id) {
            (Some(mine), Some(theirs)) if mine == theirs => true,
            // File Explorer's shortcut names no program.
            (Some(mine), _) if mine == "Microsoft.Windows.Explorer" => window
                .exe
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe")),
            _ => same(&self.target, &window.exe),
        }
    }
}

/// Call once on the thread that uses the rest of this module.
pub fn start() {
    // SAFETY: repeat initialisation on a thread is harmless.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

fn handle(window: isize) -> HWND {
    HWND(window as *mut _)
}

fn program(pid: u32) -> (PathBuf, Option<String>) {
    let (mut path, mut id) = ([0u16; 1024], [0u16; 260]);
    let (mut path_len, mut id_len) = (path.len() as u32, id.len() as u32);
    // SAFETY: buffers carry their lengths, and the handle is closed.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return Default::default();
        };
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut path_len,
        );
        let packaged =
            GetApplicationUserModelId(process, &mut id_len, Some(PWSTR(id.as_mut_ptr()))).is_ok();
        let _ = CloseHandle(process);
        let exe = named.map_or_else(
            |_| PathBuf::new(),
            |()| PathBuf::from(String::from_utf16_lossy(&path[..path_len as usize])),
        );
        // The length counts the closing null.
        let id = packaged.then(|| String::from_utf16_lossy(&id[..id_len as usize - 1]));
        (exe, id)
    }
}

fn app_id(store: &IPropertyStore) -> Option<String> {
    // SAFETY: the key is a constant, and the text returned is freed here.
    unsafe {
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let found = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        found.filter(|id| !id.is_empty())
    }
}

/// The window, if Alt+Tab would list it.
fn describe(window: HWND) -> Option<Window> {
    // SAFETY: every call accepts any window handle; buffers carry their sizes.
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            return None;
        }
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let owned = GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if style & WS_EX_APPWINDOW.0 == 0 && (owned || style & WS_EX_TOOLWINDOW.0 != 0) {
            return None;
        }
        // Store apps and other desktops leave windows that only look visible.
        let mut cloaked = 0u32;
        let asked = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if asked.is_ok() && cloaked != 0 {
            return None;
        }
        let mut title = [0u16; 256];
        let len = GetWindowTextW(window, &mut title) as usize;
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if len == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let (exe, packaged) = program(pid);
        let own: Option<IPropertyStore> = SHGetPropertyStoreForWindow(window).ok();
        Some(Window {
            handle: window.0 as isize,
            title: String::from_utf16_lossy(&title[..len]),
            id: own.as_ref().and_then(app_id).or(packaged),
            exe,
        })
    }
}

/// The open windows, front to back.
pub fn windows() -> Vec<Window> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector passed below, alive for the whole call.
        let list = unsafe { &mut *(list.0 as *mut Vec<Window>) };
        list.extend(describe(window));
        true.into()
    }
    let mut list: Vec<Window> = Vec::new();
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut list as isize)) };
    list
}

/// The taskbar pins, oldest first.
pub fn pins() -> Vec<Pin> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder = Path::new(&appdata)
        .join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    let Ok(listing) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut links: Vec<_> = listing
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
        })
        .map(|e| (e.metadata().and_then(|m| m.created()).ok(), e.path()))
        .collect();
    links.sort();
    links
        .into_iter()
        .map(|(_, link)| {
            let name = link.file_stem().unwrap_or_default();
            pin(&link, name.to_string_lossy().into_owned())
        })
        .collect()
}

/// A Store app is named to the shell by its identity, not by a file.
const STORE_APP: &str = "shell:AppsFolder\\";

/// Describes something to pin: a shortcut, program, folder, file or Store app.
pub fn pin(link: &Path, name: String) -> Pin {
    let text = link.to_string_lossy();
    if let Some(id) = text.strip_prefix(STORE_APP) {
        return Pin {
            name,
            link: link.to_path_buf(),
            id: Some(id.to_owned()),
            target: PathBuf::new(),
        };
    }
    let path = wide(link);
    // SAFETY: the path is null terminated.
    let store: Option<IPropertyStore> =
        unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_DEFAULT).ok() };
    let shortcut = link
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
    Pin {
        name,
        link: link.to_path_buf(),
        id: store.as_ref().and_then(app_id),
        target: if shortcut {
            crate::shell::target_of(link).unwrap_or_default()
        } else {
            link.to_path_buf()
        },
    }
}

pub fn foreground() -> isize {
    // SAFETY: takes nothing.
    unsafe { GetForegroundWindow().0 as isize }
}

/// Brings a window forward, or minimises it if it is already in front.
pub fn switch_to(window: isize, front: isize) {
    let window_handle = handle(window);
    // SAFETY: a stale handle makes these fail harmlessly.
    unsafe {
        if window == front {
            let _ = ShowWindow(window_handle, SW_MINIMIZE);
            return;
        }
        if IsIconic(window_handle).as_bool() {
            let _ = ShowWindow(window_handle, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window_handle);
    }
}

pub fn close(window: isize) {
    // SAFETY: asks the window to close, as its own button would.
    let _ = unsafe { PostMessageW(Some(handle(window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

fn speaker() -> Option<IAudioEndpointVolume> {
    // SAFETY: COM is initialised by `start`.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let speaker = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        speaker.Activate(CLSCTX_ALL, None).ok()
    }
}

/// The default microphone's level control.
fn microphone() -> Option<IAudioEndpointVolume> {
    // SAFETY: COM is initialised by `start`.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let microphone = devices.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        microphone.Activate(CLSCTX_ALL, None).ok()
    }
}

/// Whether the microphone is muted, or `None` without one.
pub fn microphone_muted() -> Option<bool> {
    // SAFETY: a live control.
    unsafe { microphone()?.GetMute().ok().map(BOOL::as_bool) }
}

pub fn mute_microphone(muted: bool) {
    if let Some(control) = microphone() {
        // SAFETY: a live control; no event context.
        let _ = unsafe { control.SetMute(muted, std::ptr::null()) };
    }
}

/// Sets the speaker's level, from 0 to 100, and unmutes it.
pub fn set_volume(percent: u32) {
    if let Some(control) = speaker() {
        // SAFETY: a level from 0 to 1 on a live control; no event context.
        unsafe {
            let level = percent.min(100) as f32 / 100.0;
            let _ = control.SetMasterVolumeLevelScalar(level, std::ptr::null());
            let _ = control.SetMute(false, std::ptr::null());
        }
    }
}

pub fn set_mute(muted: bool) {
    if let Some(control) = speaker() {
        // SAFETY: a live control; no event context.
        let _ = unsafe { control.SetMute(muted, std::ptr::null()) };
    }
}

/// The speaker's level from 0 to 100, and whether it is muted.
pub fn volume() -> Option<(u32, bool)> {
    let control = speaker()?;
    // SAFETY: reads from a live control.
    unsafe {
        let level = control.GetMasterVolumeLevelScalar().ok()?;
        let muted = control.GetMute().ok()?.as_bool();
        Some(((level * 100.0).round() as u32, muted))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_owns_the_windows_of_its_program() {
        let pin = Pin {
            name: "Editor".into(),
            link: "a.lnk".into(),
            id: None,
            target: "C:\\Apps\\Editor.exe".into(),
        };
        let mut window = Window {
            handle: 1,
            title: "x".into(),
            id: None,
            exe: "c:\\apps\\editor.EXE".into(),
        };
        assert!(pin.owns(&window));
        window.exe = "C:\\Apps\\Other.exe".into();
        assert!(!pin.owns(&window));
        window.id = Some("Microsoft.Windows.Explorer".into());
        let explorer = Pin {
            id: Some("Microsoft.Windows.Explorer".into()),
            target: PathBuf::new(),
            ..pin
        };
        assert!(explorer.owns(&window));
    }
}
