//! Updating Tern from its GitHub releases: once a day the dock looks for a newer
//! one, and on a yes downloads its installer, checks it against the SHA-256
//! published beside it, and runs it.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO,
    MessageBoxW,
};

use crate::{dock, tray};

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/Starmarine06/tern/releases/latest";
/// Where a release's files are. Addresses are built here, not taken from the
/// reply, so nothing else can be run.
const FILES: &str = "https://github.com/Starmarine06/tern/releases/download";
const SETUP: &str = "TernSetup.exe";
/// Lets the dock settle after signing in, before anything goes to the network.
const FIRST_LOOK: Duration = Duration::from_secs(90);
const BETWEEN: Duration = Duration::from_secs(24 * 60 * 60);

/// A newer version that has been seen.
static AVAILABLE: Mutex<Option<String>> = Mutex::new(None);
/// A check or a download is under way.
static BUSY: AtomicBool = AtomicBool::new(false);

/// The newer version seen, if any.
pub fn available() -> Option<String> {
    AVAILABLE.lock().ok()?.clone()
}

fn kept(name: &str) -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Tern")
            .join(name),
    )
}

/// Whether the dock looks by itself.
pub fn automatic() -> bool {
    !kept("no-update-check").is_some_and(|f| f.exists())
}

pub fn set_automatic(on: bool) {
    let Some(off) = kept("no-update-check") else {
        return;
    };
    // Losing this only means the choice is made again.
    if on {
        let _ = std::fs::remove_file(off);
    } else {
        let _ = off.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(off, "");
    }
}

/// `1.2.3`, as three numbers.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

fn newer(than: &str, version: &str) -> bool {
    matches!((numbers(than), numbers(version)), (Some(a), Some(b)) if b > a)
}

/// The version in GitHub's reply about the latest release.
fn tag(reply: &str) -> Option<String> {
    let after = reply.split_once("\"tag_name\"")?.1;
    let value = after.split_once('"')?.1.split_once('"')?.0;
    let version = value.strip_prefix('v')?;
    numbers(version).map(|_| version.to_owned())
}

/// Windows' own `curl`, by its full path so no other can stand in for it.
fn curl(address: &str, into: Option<&Path>) -> Result<Vec<u8>, String> {
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let mut command = Command::new(PathBuf::from(windows).join("System32\\curl.exe"));
    command
        .args(["--silent", "--show-error", "--fail", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "20", "--max-time", "600"])
        .args(["--user-agent", "Tern"])
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(file) = into {
        command.arg("--output").arg(file);
    }
    let out = command.arg(address).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(why);
    }
    Ok(out.stdout)
}

/// The latest released version.
fn latest() -> Result<String, String> {
    let reply = curl(LATEST, None)?;
    tag(&String::from_utf8_lossy(&reply)).ok_or_else(|| "GitHub named no version.".to_owned())
}

fn sha256(data: &[u8]) -> Option<String> {
    let mut hash = [0u8; 32];
    let length = u32::try_from(data.len()).ok()?;
    // SAFETY: both buffers are passed with their lengths.
    let code = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            length,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    (code == 0).then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads that version's installer and checks it.
fn fetch(version: &str) -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("There is nowhere to download to.")?;
    let folder = PathBuf::from(local).join("Tern\\update");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let setup = folder.join(SETUP);
    let sum = curl(&format!("{FILES}/v{version}/{SETUP}.sha256"), None)?;
    let wanted = String::from_utf8_lossy(&sum)
        .split_whitespace()
        .next()
        .map(str::to_ascii_lowercase)
        .ok_or("The release has no checksum.")?;
    curl(&format!("{FILES}/v{version}/{SETUP}"), Some(&setup))?;
    let got = std::fs::read(&setup).map_err(|e| e.to_string())?;
    if sha256(&got) != Some(wanted) {
        let _ = std::fs::remove_file(&setup);
        return Err("The download does not match its checksum, so it was not run.".to_owned());
    }
    Ok(setup)
}

fn install(version: &str) -> Result<(), String> {
    let setup = fetch(version)?;
    let mut command = Command::new(setup);
    command.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
    // The installer closes the dock; this has it started again afterwards.
    if dock::running() {
        command.arg("/RELAUNCH");
    }
    command.spawn().map(drop).map_err(|e| e.to_string())
}

fn say(text: &str, style: u32) -> i32 {
    let (text, title) = (tray::wide(text), tray::wide("Tern update"));
    // SAFETY: both strings are null terminated and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            style | MB_SETFOREGROUND,
        )
    }
}

/// Asks whether to update to `version`, and does it on a yes.
fn offer(version: &str) {
    let question = format!("Tern {version} is out. You have {VERSION}.\n\nUpdate now?");
    if say(&question, MB_YESNO | MB_ICONQUESTION) == IDYES
        && let Err(why) = install(version)
    {
        say(
            &format!("Tern could not update.\n\n{why}"),
            MB_OK | MB_ICONWARNING,
        );
    }
}

/// One thing at a time.
fn alone(act: impl FnOnce()) {
    if !BUSY.swap(true, Ordering::SeqCst) {
        act();
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn remember(version: &str) {
    if let Ok(mut held) = AVAILABLE.lock() {
        *held = newer(VERSION, version).then(|| version.to_owned());
    }
}

/// Looks because the user asked, and says what was found. Waits for the answers.
pub fn check_now() {
    alone(|| match latest() {
        Ok(version) => {
            remember(&version);
            if newer(VERSION, &version) {
                offer(&version);
            } else {
                let text = format!("Tern {VERSION} is the newest.");
                say(&text, MB_OK | MB_ICONINFORMATION);
            }
        }
        Err(why) => {
            let text = format!("Could not look for updates.\n\n{why}");
            say(&text, MB_OK | MB_ICONWARNING);
        }
    });
}

/// One quiet look. A new version is asked about once; after that it waits in the
/// dock's menu.
fn look() {
    alone(|| {
        let Ok(version) = latest() else {
            return;
        };
        remember(&version);
        if !newer(VERSION, &version) {
            return;
        }
        let asked = kept("update-asked");
        let before = asked.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        if before.as_deref() == Some(version.as_str()) {
            return;
        }
        if let Some(file) = asked {
            let _ = std::fs::write(file, &version);
        }
        offer(&version);
    });
}

/// Looks once a day for as long as the dock runs.
pub fn start() {
    std::thread::spawn(|| {
        std::thread::sleep(FIRST_LOOK);
        loop {
            if automatic() {
                look();
            }
            std::thread::sleep(BETWEEN);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_version_counts() {
        assert!(newer("0.2.0", "0.3.0"));
        assert!(newer("0.9.0", "0.10.0"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(!newer("0.3.0", "0.2.9"));
        assert!(!newer("0.3.0", "1.0"));
        assert!(!newer("0.3.0", "0.4.0-beta"));
    }

    #[test]
    fn reads_the_version_from_githubs_reply() {
        let reply = r#"{"url":"x","tag_name": "v1.2.3","name":"Tern 1.2.3"}"#;
        assert_eq!(tag(reply), Some("1.2.3".to_owned()));
        assert_eq!(tag(r#"{"tag_name":"v1.2/../.."}"#), None);
        assert_eq!(tag(r#"{"message":"Not Found"}"#), None);
    }

    #[test]
    fn hashes_as_everyone_else_does() {
        assert_eq!(
            sha256(b"abc").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    /// Downloads the real release. Run by hand after publishing one.
    #[test]
    #[ignore = "needs the network and a published release"]
    fn fetches_and_checks_the_published_installer() {
        let version = latest().unwrap();
        assert!(fetch(&version).unwrap().is_file(), "{version}");
    }
}
