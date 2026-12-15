//! Starting the dock when the user signs in, through the Run key.

use std::io;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
};

use crate::tray::wide;

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const NAME: &str = "TernDock";

/// The installed copy if there is one, so that a rebuild or a moved download
/// can't leave Windows pointing at nothing.
fn program() -> io::Result<PathBuf> {
    let installed = std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Programs\\Tern\\tern-shell.exe"))
        .filter(|path| path.is_file());
    installed.map_or_else(std::env::current_exe, Ok)
}

fn write(key: &str, command: Option<&str>) -> io::Result<()> {
    let (key, name) = (wide(key), wide(NAME));
    let code = match command {
        Some(command) => {
            let value = wide(command);
            // SAFETY: the strings are null terminated and the size is theirs.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    value.as_ptr().cast(),
                    (value.len() * 2) as u32,
                )
            }
        }
        // SAFETY: the strings are null terminated.
        None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) },
    };
    match code {
        ERROR_SUCCESS => Ok(()),
        // Removing what isn't there is done already.
        ERROR_FILE_NOT_FOUND if command.is_none() => Ok(()),
        _ => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

const TASK: &str = "TernDock";

/// Turns starting at sign-in on or off.
pub fn set(on: bool) -> io::Result<()> {
    if !on {
        // Both, so nothing is left behind whichever way it was set.
        tern_win::logon::delete(TASK);
        return write(RUN, None);
    }
    let program = program()?;
    match tern_win::logon::create(TASK, &program, "--dock") {
        // The task replaces the Run entry rather than doubling it.
        Ok(()) => write(RUN, None),
        // No task scheduler access: the slow Run key still beats nothing.
        Err(_) => write(RUN, Some(&format!("\"{}\" --dock", program.display()))),
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegDeleteKeyW, RegGetValueW};

    use super::*;

    fn read(key: &str) -> Option<String> {
        let (key, name) = (wide(key), wide(NAME));
        let mut text = [0u16; 512];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the buffer's size is passed and updated.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let len = (size as usize / 2).saturating_sub(1);
        (code == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..len]))
    }

    #[test]
    fn writes_and_removes_the_command() {
        // A key of our own: the real one is the user's.
        let key = format!("Software\\TernSigninTest{}", std::process::id());
        write(&key, Some("\"C:\\a b\\x.exe\" --dock")).unwrap();
        assert_eq!(read(&key).unwrap(), "\"C:\\a b\\x.exe\" --dock");
        write(&key, None).unwrap();
        assert_eq!(read(&key), None);
        write(&key, None).unwrap();
        // SAFETY: the empty key made above.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&key).as_ptr()) };
    }
}
