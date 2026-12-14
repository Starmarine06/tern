//! Which programs have a file open, using the same service Windows installers do
//! (the Restart Manager), and closing them.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmCritical, RmEndSession, RmExplorer, RmGetList,
    RmRegisterResources, RmService, RmStartSession,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::wide;

#[derive(Debug, Clone)]
pub struct Holder {
    pub id: u32,
    pub name: String,
    /// Parts of Windows, which Tern will not close.
    pub protected: bool,
}

/// A folder is checked through the files inside it, up to this many.
const FILES: usize = 500;

fn files_under(path: &Path, into: &mut Vec<PathBuf>) {
    if into.len() >= FILES {
        return;
    }
    if !path.is_dir() {
        into.push(path.to_path_buf());
        return;
    }
    // Folders that can't be read are skipped.
    let Ok(listing) = std::fs::read_dir(path) else {
        return;
    };
    for item in listing.flatten() {
        if item.file_type().is_ok_and(|t| !t.is_symlink()) {
            files_under(&item.path(), into);
        }
    }
}

fn check(code: windows::Win32::Foundation::WIN32_ERROR) -> std::io::Result<()> {
    if code.0 == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// The programs using any of `paths`. Blocks, so call it off the UI thread.
pub fn find(paths: &[PathBuf]) -> std::io::Result<Vec<Holder>> {
    let mut files = Vec::new();
    for path in paths {
        files_under(path, &mut files);
    }
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
    let pointers: Vec<PCWSTR> = names.iter().map(|n| PCWSTR(n.as_ptr())).collect();
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0u32;
    // SAFETY: the key buffer has the size the call requires.
    check(unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) })?;
    let listed: std::io::Result<Vec<RM_PROCESS_INFO>> = (|| {
        // SAFETY: the names stay alive for the whole session.
        check(unsafe { RmRegisterResources(session, Some(&pointers), None, None) })?;
        let mut found = vec![RM_PROCESS_INFO::default(); 64];
        let (mut needed, mut count, mut reasons) = (0u32, found.len() as u32, 0u32);
        // SAFETY: `count` says how many records fit and receives how many came.
        check(unsafe {
            RmGetList(
                session,
                &mut needed,
                &mut count,
                Some(found.as_mut_ptr()),
                &mut reasons,
            )
        })?;
        found.truncate(count as usize);
        Ok(found)
    })();
    // SAFETY: ends the session opened above.
    let _ = unsafe { RmEndSession(session) };
    let found = listed?;
    Ok(found
        .iter()
        .map(|info| {
            let end = info
                .strAppName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.strAppName.len());
            let id = info.Process.dwProcessId;
            let kind = info.ApplicationType;
            Holder {
                id,
                name: String::from_utf16_lossy(&info.strAppName[..end]),
                protected: kind == RmCritical
                    || kind == RmExplorer
                    || kind == RmService
                    || id == std::process::id(),
            }
        })
        .collect())
}

unsafe extern "system" fn ask_to_close(window: HWND, data: LPARAM) -> BOOL {
    let mut owner = 0u32;
    // SAFETY: a window handed to us by EnumWindows.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut owner));
        if owner == data.0 as u32 && IsWindowVisible(window).as_bool() {
            // A program with unsaved work will ask before it goes.
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    true.into()
}

/// Asks a program to close, the same as pressing its close button.
pub fn close(id: u32) {
    // SAFETY: the callback only uses the process id passed here.
    let _ = unsafe { EnumWindows(Some(ask_to_close), LPARAM(id as isize)) };
}

/// Ends a program at once. Anything unsaved in it is lost.
pub fn end(id: u32) -> windows::core::Result<()> {
    // SAFETY: a handle opened only to terminate, then closed.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, false, id)?;
        let result = TerminateProcess(process, 1);
        let _ = CloseHandle(process);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_this_process_holding_a_file_and_protects_it() {
        let path = std::env::temp_dir().join(format!("tern-held-{}.txt", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        let open = std::fs::File::open(&path).unwrap();
        let holders = find(std::slice::from_ref(&path)).unwrap();
        let me = holders.iter().find(|h| h.id == std::process::id()).unwrap();
        assert!(me.protected, "{me:?}");
        drop(open);
        assert!(find(std::slice::from_ref(&path)).unwrap().is_empty());
        std::fs::remove_file(path).unwrap();
    }
}
