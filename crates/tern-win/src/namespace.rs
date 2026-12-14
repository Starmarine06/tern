//! Places that aren't on a drive: phones, cameras and the network. Windows
//! exposes them through the shell, addressed by "parsing names".

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::core::{PCWSTR, Result};

use crate::wide;

pub const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
pub const NETWORK: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    /// What to hand back to the shell to reach this item.
    pub parsing: String,
    pub folder: bool,
    /// Whether it is an ordinary file or folder on a drive.
    pub on_disk: bool,
}

fn text(item: &IShellItem, form: SIGDN) -> Option<String> {
    // SAFETY: the returned string is ours to free once copied.
    unsafe {
        let name = item.GetDisplayName(form).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        text
    }
}

/// What is inside a shell folder. Blocks, sometimes for seconds, so call it off
/// the UI thread.
pub fn list(parsing: &str) -> Result<Vec<Item>> {
    // SAFETY: repeat initialisation on a thread is harmless.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let name = wide(std::path::Path::new(parsing));
    // SAFETY: the name is null terminated and outlives the call.
    let folder: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)? };
    // SAFETY: a standard handler id on a live item.
    let children: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems)? };
    let mut found = Vec::new();
    loop {
        let mut next = [None];
        let mut got = 0u32;
        // SAFETY: room for exactly one item, and its count.
        unsafe { children.Next(&mut next, Some(&mut got))? };
        let Some(item) = next[0].take().filter(|_| got == 1) else {
            break;
        };
        // SAFETY: asks only about these two attributes.
        let flags =
            unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM) }.unwrap_or_default();
        let (Some(name), Some(parsing)) = (
            text(&item, SIGDN_NORMALDISPLAY),
            text(&item, SIGDN_DESKTOPABSOLUTEPARSING),
        ) else {
            continue;
        };
        let on_disk = flags.0 & SFGAO_FILESYSTEM.0 != 0;
        // Windows hides known extensions in display names, so real files are
        // named from their path.
        let name = std::path::Path::new(&parsing)
            .file_name()
            .filter(|_| on_disk)
            .map_or(name, |n| n.to_string_lossy().into_owned());
        found.push(Item {
            name,
            parsing,
            folder: flags.0 & SFGAO_FOLDER.0 != 0,
            on_disk,
        });
    }
    Ok(found)
}

/// Phones, cameras and media players listed under This PC.
pub fn devices() -> Vec<Item> {
    // A failure here only means no devices are shown.
    list(THIS_PC)
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.folder && !i.on_disk && i.parsing.contains("\\\\?\\"))
        .collect()
}

/// Computers Windows can see on the network.
pub fn computers() -> Result<Vec<Item>> {
    Ok(list(NETWORK)?
        .into_iter()
        .filter(|i| i.parsing.starts_with("\\\\"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_this_pc_through_the_shell() {
        let items = list(THIS_PC).unwrap();
        assert!(
            items
                .iter()
                .any(|i| i.parsing.eq_ignore_ascii_case("C:\\") && i.folder),
            "{items:?}"
        );
        assert!(devices().iter().all(|d| !d.on_disk));
    }
}
