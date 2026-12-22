//! Cut and copied files, in the same clipboard format Explorer uses, so they
//! can be pasted between the two.

use std::path::PathBuf;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows::core::{Result, w};

use crate::wide;

/// The clipboard is shared by every program; this closes it however we leave.
struct Open;

impl Open {
    fn new() -> Result<Self> {
        let mut last = None;
        // Another program may be holding it for a moment.
        for _ in 0..20 {
            // SAFETY: no owner window is needed for reading or writing global memory.
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Self),
                Err(err) => last = Some(err),
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(last.expect("the loop ran"))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: only constructed after a successful OpenClipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Hands a block of bytes to the clipboard, which owns it from then on.
fn put(format: u32, bytes: &[u8]) -> Result<()> {
    // SAFETY: the block is sized for `bytes`, filled while locked, and freed
    // here only if the clipboard did not take ownership.
    unsafe {
        let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let at = GlobalLock(block);
        if at.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
        // Reports an error when the lock count reaches zero, which is success.
        let _ = GlobalUnlock(block);
        if let Err(err) = SetClipboardData(format, Some(HANDLE(block.0))) {
            let _ = GlobalFree(Some(block));
            return Err(err);
        }
    }
    Ok(())
}

fn effect_format() -> u32 {
    // SAFETY: a constant, null terminated name.
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

pub fn set_files(files: &[PathBuf], cut: bool) -> Result<()> {
    let header = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: false.into(),
        fWide: true.into(),
    };
    // SAFETY: DROPFILES is a plain packed struct with no padding to leak.
    let mut bytes = unsafe {
        std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>())
    }
    .to_vec();
    // Each path ends in a null, and one more null ends the list.
    for path in files {
        bytes.extend(wide(path).iter().flat_map(|c| c.to_le_bytes()));
    }
    bytes.extend([0, 0]);
    let effect = if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };

    let _open = Open::new()?;
    // SAFETY: the clipboard is open on this thread.
    unsafe { EmptyClipboard()? };
    put(u32::from(CF_HDROP.0), &bytes)?;
    put(effect_format(), &effect.0.to_le_bytes())
}

/// The paths in a list of dropped or copied files.
pub(crate) fn files_in(drop: HDROP) -> Vec<PathBuf> {
    // SAFETY: the handle is live for the duration of the caller's use of it.
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        (0..count)
            .map(|i| {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut name = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut name));
                PathBuf::from(String::from_utf16_lossy(&name[..len]))
            })
            .collect()
    }
}

/// The files on the clipboard and whether they were cut. `None` if there are none.
pub fn files() -> Option<(Vec<PathBuf>, bool)> {
    let _open = Open::new().ok()?;
    // SAFETY: the clipboard is open; the handles stay owned by the clipboard and
    // are only read while it is open.
    unsafe {
        let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).ok()?.0);
        let files = files_in(drop);
        let cut = GetClipboardData(effect_format())
            .ok()
            .is_some_and(|handle| {
                let block = HGLOBAL(handle.0);
                let at = GlobalLock(block).cast::<u32>();
                let cut = !at.is_null() && at.read_unaligned() & DROPEFFECT_MOVE.0 != 0;
                let _ = GlobalUnlock(block);
                cut
            });
        Some((files, cut))
    }
}

/// The plain text on the clipboard, if there is any.
pub fn text() -> Option<String> {
    let _open = Open::new().ok()?;
    // SAFETY: the clipboard is open; the block is only read while locked, up
    // to its own terminating zero.
    unsafe {
        let block = HGLOBAL(GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?.0);
        let at = GlobalLock(block).cast::<u16>();
        if at.is_null() {
            return None;
        }
        let mut len = 0;
        while at.add(len).read_unaligned() != 0 {
            len += 1;
        }
        let units = std::slice::from_raw_parts(at, len);
        let text = String::from_utf16_lossy(units);
        let _ = GlobalUnlock(block);
        Some(text)
    }
}

/// Used after pasting cut files, so they can't be pasted a second time.
pub fn clear() -> Result<()> {
    let _open = Open::new()?;
    // SAFETY: the clipboard is open on this thread.
    unsafe { EmptyClipboard() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replaces whatever is on the real clipboard, so it only runs when asked.
    #[test]
    #[ignore = "overwrites the clipboard"]
    fn round_trips_through_the_real_clipboard() {
        let list = vec![PathBuf::from("C:\\a b.txt"), PathBuf::from("C:\\ünï")];
        for cut in [true, false] {
            set_files(&list, cut).unwrap();
            assert_eq!(files(), Some((list.clone(), cut)));
        }
        clear().unwrap();
        assert_eq!(files(), None);
    }
}
