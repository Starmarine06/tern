//! Making Windows open folders and Win+E in Tern, and putting Explorer back.
//!
//! Everything is written under the current user's own classes, so no admin rights
//! are needed and other accounts are untouched.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::PCWSTR;

use crate::wide;

/// The verb Tern adds to folders and drives.
const VERB: &str = "tern";
/// Starts the Win+E listener at sign-in.
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const LISTENER: &str = "TernHotkey";

/// What Explorer runs for Win+E.
const WIN_E: &str = "CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

fn w(text: &str) -> Vec<u16> {
    wide(Path::new(text))
}

fn check(code: windows::Win32::Foundation::WIN32_ERROR) -> std::io::Result<()> {
    // Removing something that isn't there is what was wanted anyway.
    if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// `name` empty means the key's default value.
fn set(key: &str, name: &str, value: &str) -> std::io::Result<()> {
    let (key, name, value) = (w(key), w(name), w(value));
    // SAFETY: all three strings are null terminated; the size is in bytes.
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
    })
}

fn get(key: &str) -> Option<String> {
    let key = w(key);
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: the buffer's size in bytes is passed and updated in place.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if code != ERROR_SUCCESS {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..len]))
}

fn delete_tree(key: &str) -> std::io::Result<()> {
    let key = w(key);
    // SAFETY: a null terminated subkey of the current user's hive.
    check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) })
}

fn delete_default(key: &str) -> std::io::Result<()> {
    let key = w(key);
    // SAFETY: as above; a null name means the default value.
    check(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR::null()) })
}

pub struct Takeover {
    /// The registry key the classes live under; the tests use a scratch one.
    base: String,
}

impl Default for Takeover {
    fn default() -> Self {
        Self::under("Software\\Classes")
    }
}

impl Takeover {
    pub fn under(base: &str) -> Self {
        Self { base: base.into() }
    }

    fn key(&self, rest: &str) -> String {
        format!("{}\\{rest}", self.base)
    }

    fn win_e_command(&self) -> String {
        self.key(&format!("{WIN_E}\\shell\\opennewwindow\\command"))
    }

    pub fn is_on(&self) -> bool {
        get(&self.key("Directory\\shell")).as_deref() == Some(VERB)
    }

    /// `exe` must stay where it is for as long as this is on.
    pub fn turn_on(&self, exe: &Path) -> std::io::Result<()> {
        let exe = exe.display().to_string();
        // Never take over from another file manager behind the user's back.
        let theirs = |value: Option<String>| {
            value.is_some_and(|v| !v.is_empty() && !v.to_lowercase().contains("tern"))
        };
        if theirs(get(&self.win_e_command()))
            || theirs(get(&self.key("Directory\\shell")))
            || theirs(get(&self.key("Drive\\shell")))
        {
            return Err(std::io::Error::other(
                "another program already opens folders; turn that off first",
            ));
        }
        for class in ["Directory", "Drive"] {
            let command = self.key(&format!("{class}\\shell\\{VERB}\\command"));
            set(&command, "", &format!("\"{exe}\" \"%1\""))?;
            set(&self.key(&format!("{class}\\shell")), "", VERB)?;
        }
        set(&self.win_e_command(), "", &format!("\"{exe}\""))?;
        // An empty value hides Explorer's own handler, which would win otherwise.
        set(&self.win_e_command(), "DelegateExecute", "")?;
        notify();
        Ok(())
    }

    pub fn turn_off(&self) -> std::io::Result<()> {
        for class in ["Directory", "Drive"] {
            let shell = self.key(&format!("{class}\\shell"));
            if get(&shell).as_deref() == Some(VERB) {
                delete_default(&shell)?;
            }
            delete_tree(&self.key(&format!("{class}\\shell\\{VERB}")))?;
        }
        if get(&self.win_e_command()).is_some_and(|v| v.to_lowercase().contains("tern")) {
            delete_tree(&self.key(WIN_E))?;
        }
        notify();
        Ok(())
    }

    /// A file that undoes the change by double-clicking, with or without Tern.
    pub fn restore_file(&self) -> String {
        let base = format!("HKEY_CURRENT_USER\\{}", self.base);
        format!(
            "Windows Registry Editor Version 5.00\r\n\r\n\
             [{base}\\Directory\\shell]\r\n@=-\r\n\r\n\
             [-{base}\\Directory\\shell\\{VERB}]\r\n\r\n\
             [{base}\\Drive\\shell]\r\n@=-\r\n\r\n\
             [-{base}\\Drive\\shell\\{VERB}]\r\n\r\n\
             [-{base}\\{WIN_E}]\r\n\r\n\
             [HKEY_CURRENT_USER\\{RUN}]\r\n\"{LISTENER}\"=-\r\n"
        )
    }
}

fn notify() {
    // SAFETY: tells the shell to reread file associations; no pointers are passed.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn local(rest: &str) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
    Ok(PathBuf::from(base).join(rest))
}

/// Copies this program somewhere permanent, so a rebuild or a moved download
/// can't leave Windows pointing at nothing.
pub fn install() -> std::io::Result<PathBuf> {
    let source = std::env::current_exe()?;
    let target = local("Programs\\Tern\\tern.exe")?;
    if source == target {
        return Ok(target);
    }
    replace(&source, &target)?;
    Ok(target)
}

/// Puts a copy of `source` at `target`, even while the old one is running.
fn replace(source: &Path, target: &Path) -> std::io::Result<()> {
    if let Some(folder) = target.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if target.exists() {
        // A running copy can be renamed but not overwritten. One from an
        // earlier update may still be running too, so take a name that is free.
        let free = |path: &PathBuf| std::fs::remove_file(path).is_ok() || !path.exists();
        let old = std::iter::once("old".to_owned())
            .chain((1..100).map(|n| format!("old{n}")))
            .map(|ending| target.with_extension(ending))
            .find(free)
            .ok_or_else(|| std::io::Error::other("too many old copies are still running"))?;
        std::fs::rename(target, old)?;
    }
    std::fs::copy(source, target)?;
    Ok(())
}

/// Puts Tern in the Start menu, which is also where search looks.
fn add_to_start(exe: &Path) -> std::io::Result<()> {
    let appdata =
        std::env::var_os("APPDATA").ok_or_else(|| std::io::Error::other("APPDATA is not set"))?;
    let link = PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs\\Tern.lnk");
    crate::shell::link_to(exe, &link).map_err(std::io::Error::other)
}

/// Installs, writes the restore file, then switches over.
pub fn enable() -> std::io::Result<PathBuf> {
    let exe = install()?;
    add_to_start(&exe)?;
    let takeover = Takeover::default();
    let restore = local("Tern\\restore-explorer.reg")?;
    if let Some(folder) = restore.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&restore, takeover.restore_file())?;
    takeover.turn_on(&exe)?;
    // Explorer keeps Win+E for itself whatever the registry says, so a small
    // listener takes it. It starts now and at each sign-in.
    // A sign-in task rather than a Run value: the Run key starts programs about
    // 30 s apart, so Win+E would open Explorer for minutes after boot.
    match crate::logon::create(LISTENER, &exe, "--hotkey") {
        Ok(()) => delete_run_value()?,
        Err(_) => set(RUN, LISTENER, &format!("\"{}\" --hotkey", exe.display()))?,
    }
    std::process::Command::new(&exe).arg("--hotkey").spawn()?;
    Ok(restore)
}

/// Gives folders and Win+E back to Explorer.
pub fn disable() -> std::io::Result<()> {
    crate::hotkey::stop();
    crate::logon::delete(LISTENER);
    delete_run_value()?;
    Takeover::default().turn_off()
}

fn delete_run_value() -> std::io::Result<()> {
    let (run, name) = (w(RUN), w(LISTENER));
    // SAFETY: null terminated strings under the current user's hive.
    check(unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(run.as_ptr()),
            PCWSTR(name.as_ptr()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_works_while_an_older_copy_is_still_held() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("tern-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, target) = (dir.join("new.bin"), dir.join("tern.exe"));
        std::fs::write(&new, "two").unwrap();
        std::fs::write(&target, "one").unwrap();
        std::fs::write(target.with_extension("old"), "zero").unwrap();
        // Shared with nobody, so it can be neither removed nor replaced.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(target.with_extension("old"))
            .unwrap();
        replace(&new, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
        let kept = std::fs::read_to_string(target.with_extension("old1")).unwrap();
        assert_eq!(kept, "one");
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn switches_on_and_off_leaving_nothing_behind() {
        let root = format!("Software\\TernTest-{}", std::process::id());
        let takeover = Takeover::under(&root);
        assert!(!takeover.is_on());
        takeover.turn_on(Path::new("C:\\x y\\tern.exe")).unwrap();
        assert!(takeover.is_on());
        assert_eq!(
            get(&format!("{root}\\Drive\\shell\\tern\\command")).unwrap(),
            "\"C:\\x y\\tern.exe\" \"%1\""
        );
        assert_eq!(
            get(&takeover.win_e_command()).unwrap(),
            "\"C:\\x y\\tern.exe\""
        );
        takeover.turn_off().unwrap();
        assert!(!takeover.is_on());
        assert!(get(&takeover.win_e_command()).is_none());
        assert!(get(&format!("{root}\\Directory\\shell\\tern\\command")).is_none());

        // Someone else's handler is left alone.
        set(&takeover.win_e_command(), "", "\"C:\\other\\files.exe\"").unwrap();
        assert!(takeover.turn_on(Path::new("C:\\tern.exe")).is_err());
        takeover.turn_off().unwrap();
        assert_eq!(
            get(&takeover.win_e_command()).unwrap(),
            "\"C:\\other\\files.exe\""
        );
        delete_tree(&root).unwrap();
    }
}
