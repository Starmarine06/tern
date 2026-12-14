//! Mapped drives, servers and their shares.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, NO_ERROR};
use windows::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
use windows::Win32::NetworkManagement::WNet::{
    CONNECT_INTERACTIVE, CONNECT_PROMPT, NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection3W,
    WNetConnectionDialog, WNetDisconnectDialog, WNetGetConnectionW,
};
use windows::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1, STYPE_SPECIAL};
use windows::core::{PCWSTR, PWSTR};

use crate::wide;

/// The `\\server\share` behind a mapped drive such as `Z:`. Answers at once, even
/// when the server is unreachable.
pub fn target_of(drive: &str) -> Option<String> {
    let local = wide(Path::new(drive));
    let mut remote = [0u16; 1024];
    let mut len = remote.len() as u32;
    // SAFETY: the name is null terminated and the buffer's length is passed.
    let code = unsafe {
        WNetGetConnectionW(
            PCWSTR(local.as_ptr()),
            Some(PWSTR(remote.as_mut_ptr())),
            &mut len,
        )
    };
    if code != NO_ERROR {
        return None;
    }
    let end = remote.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&remote[..end]))
}

/// The server's name if `path` is just `\\server`, which isn't a folder.
pub fn server_of(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let name = text.strip_prefix("\\\\")?.trim_end_matches('\\');
    let plain = !name.is_empty() && !name.contains(['\\', '/']) && name != "?" && name != ".";
    plain.then(|| name.to_owned())
}

/// The folders a server offers, leaving out administrative ones. Blocks, so
/// call it off the UI thread.
pub fn shares(server: &str) -> std::io::Result<Vec<PathBuf>> {
    let name = wide(Path::new(&format!("\\\\{server}")));
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    // SAFETY: the server name is null terminated; `buffer` receives an array we
    // free below.
    let code = unsafe {
        NetShareEnum(
            PCWSTR(name.as_ptr()),
            1,
            &mut buffer,
            MAX_PREFERRED_LENGTH,
            &mut read,
            &mut total,
            None,
        )
    };
    if code != 0 {
        return Err(std::io::Error::from_raw_os_error(code as i32));
    }
    let mut found = Vec::new();
    // SAFETY: on success the buffer holds `read` records of the level asked for.
    unsafe {
        let records = std::slice::from_raw_parts(buffer.cast::<SHARE_INFO_1>(), read as usize);
        for record in records {
            let kind = record.shi1_type.0;
            // The low bits give the kind; zero is a disk.
            if kind & STYPE_SPECIAL.0 == 0
                && kind & 0xFF == 0
                && let Ok(share) = record.shi1_netname.to_string()
            {
                found.push(PathBuf::from(format!("\\\\{server}\\{share}")));
            }
        }
        NetApiBufferFree(Some(buffer.cast_const().cast()));
    }
    Ok(found)
}

fn window(handle: isize) -> HWND {
    HWND(handle as *mut _)
}

/// Windows' "Map network drive" dialog. Runs until it is closed.
pub fn map_drive(owner: isize) {
    // SAFETY: a modal dialog owned by our window, or by none.
    let _ = unsafe { WNetConnectionDialog(window(owner), RESOURCETYPE_DISK.0) };
}

pub fn disconnect_drive(owner: isize) {
    // SAFETY: as above.
    let _ = unsafe { WNetDisconnectDialog(Some(window(owner)), RESOURCETYPE_DISK.0) };
}

/// Asks for a user name and password for a share, the way Explorer does.
pub fn sign_in(owner: isize, share: &Path) -> std::io::Result<()> {
    // Credentials belong to the share, not to a folder inside it.
    let text = share.to_string_lossy();
    let root: Vec<&str> = text.trim_start_matches('\\').split('\\').take(2).collect();
    let mut remote = wide(Path::new(&format!("\\\\{}", root.join("\\"))));
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpRemoteName: PWSTR(remote.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: the resource and its name outlive the call.
    let code = unsafe {
        WNetAddConnection3W(
            Some(window(owner)),
            &resource,
            PCWSTR::null(),
            PCWSTR::null(),
            CONNECT_INTERACTIVE | CONNECT_PROMPT,
        )
    };
    if code == NO_ERROR {
        return Ok(());
    }
    Err(std::io::Error::from_raw_os_error(code.0 as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_bare_server_from_a_folder() {
        let server = |p: &str| server_of(Path::new(p));
        assert_eq!(server("\\\\nas"), Some("nas".into()));
        assert_eq!(server("\\\\nas\\"), Some("nas".into()));
        for not_one in ["\\\\nas\\media", "C:\\x", "\\\\?\\C:", "\\\\", "nas"] {
            assert_eq!(server(not_one), None, "{not_one}");
        }
    }

    /// Against this PC, which needs no network.
    #[test]
    fn lists_shares_without_the_hidden_ones() {
        if let Ok(found) = shares("localhost") {
            assert!(found.iter().all(|s| !s.to_string_lossy().ends_with('$')));
        }
        assert_eq!(target_of("C:"), None);
    }
}
