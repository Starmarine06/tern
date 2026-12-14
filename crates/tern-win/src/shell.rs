//! Small things Windows already knows how to do.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::{
    IShellLinkW, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SHOP_FILEPATH, SHObjectProperties,
    SHOpenWithDialog, ShellLink,
};
use windows::Win32::UI::Shell::{SHGetPathFromIDListW, SHParseDisplayName};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
};
use windows::core::{Interface, PCWSTR, Result, w};

use crate::wide;

const NO_WINDOW: u32 = 0x0800_0000;

fn window(handle: isize) -> Option<HWND> {
    (handle != 0).then_some(HWND(handle as *mut _))
}

/// The folder behind a name such as `shell:downloads` or `shell:startup`.
pub fn resolve(name: &str) -> Option<PathBuf> {
    let name = wide(Path::new(name));
    let mut path = [0u16; 260];
    let mut id = std::ptr::null_mut();
    // SAFETY: the name is null terminated; the id list is freed after use.
    unsafe {
        SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id, 0, None).ok()?;
        let found = SHGetPathFromIDListW(id, &mut path).as_bool();
        CoTaskMemFree(Some(id.cast()));
        let len = path.iter().position(|&c| c == 0)?;
        found.then(|| PathBuf::from(String::from_utf16_lossy(&path[..len])))
    }
}

/// A yes or no question, with No as the default.
pub fn confirm(owner: isize, question: &str) -> bool {
    let text = wide(Path::new(question));
    // SAFETY: both strings are null terminated and outlive the call.
    unsafe {
        MessageBoxW(
            window(owner),
            PCWSTR(text.as_ptr()),
            w!("Tern"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

/// The accent colour chosen in Windows settings.
pub fn accent() -> Option<[u8; 3]> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: a four byte value read into a four byte buffer.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    let [r, g, b, _] = value.to_le_bytes();
    (code.is_ok()).then_some([r, g, b])
}

/// The Properties dialog. Call from the window's own thread.
pub fn properties(owner: isize, path: &Path) -> bool {
    let path = wide(path);
    // SAFETY: the path is null terminated and outlives the call.
    unsafe {
        SHObjectProperties(
            window(owner),
            SHOP_FILEPATH,
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
        )
        .as_bool()
    }
}

/// Windows' "How do you want to open this file?" dialog.
pub fn open_with(owner: isize, path: &Path) -> Result<()> {
    let path = wide(path);
    let info = OPENASINFO {
        pcszFile: PCWSTR(path.as_ptr()),
        pcszClass: PCWSTR::null(),
        oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION,
    };
    // SAFETY: `info` and the path it points to outlive the call.
    unsafe { SHOpenWithDialog(window(owner), &info) }
}

/// Windows Terminal in `folder`, or the old console if it isn't installed.
pub fn terminal(folder: &Path) -> std::io::Result<()> {
    if Command::new("wt.exe").arg("-d").arg(folder).spawn().is_ok() {
        return Ok(());
    }
    Command::new("cmd.exe")
        .current_dir(folder)
        .spawn()
        .map(drop)
}

fn tar(args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    // The copy that ships with Windows, not whatever is first on the PATH.
    let root = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let exe = Path::new(&root).join("System32").join("tar.exe");
    let output = Command::new(exe)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(std::io::Error::other(message))
}

/// Writes `items`, which share a folder, into the new archive `zip`.
pub fn compress(items: &[PathBuf], zip: &Path) -> std::io::Result<()> {
    if zip.exists() {
        return Err(std::io::Error::other("that archive already exists"));
    }
    let Some(parent) = items.first().and_then(|i| i.parent()) else {
        return Ok(());
    };
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "-a".as_ref(),
        "-c".as_ref(),
        "-f".as_ref(),
        zip.as_os_str(),
        "-C".as_ref(),
        parent.as_os_str(),
    ];
    args.extend(items.iter().filter_map(|i| i.file_name()));
    tar(&args)
}

/// Unpacks `zip` into the new folder `into`, never over existing files.
pub fn extract(zip: &Path, into: &Path) -> std::io::Result<()> {
    std::fs::create_dir(into)?;
    tar(&[
        "-x".as_ref(),
        "-f".as_ref(),
        zip.as_os_str(),
        "-C".as_ref(),
        into.as_os_str(),
    ])
}

fn target_of(shortcut: &Path) -> Result<PathBuf> {
    let path = wide(shortcut);
    let mut target = [0u16; 1024];
    // SAFETY: COM is initialised by the caller; buffers carry their lengths.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
        link.cast::<IPersistFile>()?
            .Load(PCWSTR(path.as_ptr()), STGM_READ)?;
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
    }
    let len = target.iter().position(|&c| c == 0).unwrap_or(0);
    Ok(PathBuf::from(String::from_utf16_lossy(&target[..len])))
}

/// Recently opened files, newest first. Blocks, so call it off the UI thread.
pub fn recent(limit: usize) -> Vec<PathBuf> {
    // SAFETY: repeat initialisation on a thread is harmless.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder = Path::new(&appdata).join("Microsoft\\Windows\\Recent");
    let Ok(listing) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut links: Vec<_> = listing
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "lnk"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut found: Vec<PathBuf> = Vec::new();
    for (_, link) in links {
        if found.len() >= limit {
            break;
        }
        if let Ok(target) = target_of(&link)
            && target.is_file()
            && !found.contains(&target)
        {
            found.push(target);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_where_a_shortcut_points() {
        let file = std::env::temp_dir().join(format!("tern-target-{}.txt", std::process::id()));
        fs::write(&file, "x").unwrap();
        let link = file.with_extension("lnk");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (target, saved) = (wide(&file), wide(&link));
                // SAFETY: COM is used on this scoped thread only; strings outlive the calls.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    let made: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).unwrap();
                    made.SetPath(PCWSTR(target.as_ptr())).unwrap();
                    let stored = made.cast::<IPersistFile>().unwrap();
                    stored.Save(PCWSTR(saved.as_ptr()), true).unwrap();
                }
                let read = target_of(&link).unwrap();
                assert_eq!(read.file_name(), file.file_name());
                assert!(read.is_file());
            });
        });
        fs::remove_file(file).unwrap();
        fs::remove_file(link).unwrap();
    }

    #[test]
    fn zips_and_unzips_without_overwriting() {
        let root = std::env::temp_dir().join(format!("tern-zip-{}", std::process::id()));
        fs::create_dir_all(root.join("in")).unwrap();
        fs::write(root.join("in/a b.txt"), "hi").unwrap();
        let zip = root.join("out.zip");
        compress(&[root.join("in")], &zip).unwrap();
        assert!(compress(&[root.join("in")], &zip).is_err());
        extract(&zip, &root.join("back")).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("back/in/a b.txt")).unwrap(),
            "hi"
        );
        assert!(extract(&zip, &root.join("back")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
