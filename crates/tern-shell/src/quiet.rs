//! The "Quiet Windows" panel: switches that turn off Windows 11 annoyances for the
//! current user only. Each switch remembers what every value it touches held
//! before, so turning it off puts back exactly that, or removes what was absent.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyW, RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW, RegOpenKeyExW,
    RegSetKeyValueW,
};

use crate::look::Look;
use crate::menu::{self, Row};
use crate::tray::wide;
use crate::updates;

/// The row in the dock's settings menu that opens the panel.
pub const ENTRY: usize = 500;
const UPDATES: usize = 510;

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const DELIVERY: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Search";
const CLASSIC: &str = r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";
const CLASSIC_SERVER: &str =
    r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32";

/// A value or key, under HKCU.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Dword(u32),
    Text(String),
}

/// What a write asks for: a DWORD, a string, or simply that a key exists.
#[derive(Clone, Copy, Debug)]
pub enum Want {
    Dword(u32),
    Text(&'static str),
    Key,
}

/// One value (or key, for `Want::Key`) that a switch sets.
pub struct Write {
    pub key: &'static str,
    pub name: &'static str,
    pub want: Want,
}

/// One switch. On means the annoyance is off.
pub struct Switch {
    pub id: usize,
    pub glyph: &'static str,
    pub label: &'static str,
    pub writes: &'static [Write],
}

const fn dword(key: &'static str, name: &'static str) -> Write {
    Write {
        key,
        name,
        want: Want::Dword(0),
    }
}

/// The switches, in the order the panel shows them. Ids are 501 to 507.
pub const SWITCHES: [Switch; 7] = [
    Switch {
        id: 501,
        glyph: "\u{E721}",
        label: "Hide web results in search",
        writes: &[dword(SEARCH, "BingSearchEnabled")],
    },
    Switch {
        id: 502,
        glyph: "\u{E713}",
        label: "Hide Start suggestions",
        writes: &[dword(EXPLORER, "Start_IrisRecommendations")],
    },
    Switch {
        id: 503,
        glyph: "\u{E7BA}",
        label: "Hide tips and suggestions",
        writes: &[dword(DELIVERY, "SubscribedContent-338389Enabled")],
    },
    Switch {
        id: 504,
        glyph: "\u{E72E}",
        label: "Hide lock screen ads",
        writes: &[
            dword(DELIVERY, "RotatingLockScreenEnabled"),
            dword(DELIVERY, "RotatingLockScreenOverlayEnabled"),
            dword(DELIVERY, "SubscribedContent-338387Enabled"),
        ],
    },
    Switch {
        id: 505,
        glyph: "\u{E8FC}",
        label: "Hide the Widgets button",
        writes: &[dword(EXPLORER, "TaskbarDa")],
    },
    Switch {
        id: 506,
        glyph: "\u{E8D4}",
        label: "Hide the Copilot button",
        writes: &[dword(EXPLORER, "ShowCopilotButton")],
    },
    Switch {
        id: 507,
        glyph: "\u{E8A7}",
        label: "Classic right-click menu",
        // The key's presence is the switch. Its parent is recorded too, so that
        // turning off removes only what was made.
        writes: &[
            Write {
                key: CLASSIC,
                name: "",
                want: Want::Key,
            },
            Write {
                key: CLASSIC_SERVER,
                name: "",
                want: Want::Key,
            },
            Write {
                key: CLASSIC_SERVER,
                name: "",
                want: Want::Text(""),
            },
        ],
    },
];

/// The registry, under HKCU. Tests use a fake.
pub trait Registry {
    fn value(&self, key: &str, name: &str) -> Option<Value>;
    fn key_exists(&self, key: &str) -> bool;
    fn set(&self, key: &str, name: &str, value: &Value) -> io::Result<()>;
    fn create_key(&self, key: &str) -> io::Result<()>;
    fn delete_value(&self, key: &str, name: &str) -> io::Result<()>;
    /// Removes a key only when it has nothing in it.
    fn delete_key(&self, key: &str) -> io::Result<()>;
}

/// The real registry, HKEY_CURRENT_USER only.
pub struct Current;

fn code(error: u32) -> io::Result<()> {
    match error {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND => Ok(()),
        _ => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

/// An empty name is the key's default value, which the API takes as null.
fn name_of(name: &str) -> Vec<u16> {
    if name.is_empty() {
        Vec::new()
    } else {
        wide(name)
    }
}

impl Registry for Current {
    fn value(&self, key: &str, name: &str) -> Option<Value> {
        let (key, name) = (wide(key), name_of(name));
        let name_ptr = if name.is_empty() {
            std::ptr::null()
        } else {
            name.as_ptr()
        };
        let mut dword: u32 = 0;
        let mut size = 4u32;
        // SAFETY: the buffer is a DWORD and its size is passed.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name_ptr,
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut dword as *mut u32).cast(),
                &mut size,
            )
        };
        if code == ERROR_SUCCESS {
            return Some(Value::Dword(dword));
        }
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the buffer's size is passed and updated.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if code != ERROR_SUCCESS {
            return None;
        }
        let len = (size as usize / 2).saturating_sub(1);
        Some(Value::Text(String::from_utf16_lossy(&text[..len])))
    }

    fn key_exists(&self, key: &str) -> bool {
        let key = wide(key);
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: the handle is closed below when it was opened.
        let code =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut handle) };
        if code == ERROR_SUCCESS {
            // SAFETY: the handle came from RegOpenKeyExW.
            unsafe { RegCloseKey(handle) };
            true
        } else {
            false
        }
    }

    fn set(&self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        let (key, name) = (wide(key), name_of(name));
        let name_ptr = if name.is_empty() {
            std::ptr::null()
        } else {
            name.as_ptr()
        };
        let code = match value {
            Value::Dword(number) => {
                // SAFETY: the data is a DWORD of the size given.
                unsafe {
                    RegSetKeyValueW(
                        HKEY_CURRENT_USER,
                        key.as_ptr(),
                        name_ptr,
                        REG_DWORD,
                        (number as *const u32).cast(),
                        4,
                    )
                }
            }
            Value::Text(text) => {
                let data = wide(text);
                // SAFETY: the data is the null terminated string and its size.
                unsafe {
                    RegSetKeyValueW(
                        HKEY_CURRENT_USER,
                        key.as_ptr(),
                        name_ptr,
                        REG_SZ,
                        data.as_ptr().cast(),
                        (data.len() * 2) as u32,
                    )
                }
            }
        };
        code_strict(code)
    }

    fn create_key(&self, key: &str) -> io::Result<()> {
        let key = wide(key);
        let mut handle: HKEY = std::ptr::null_mut();
        // SAFETY: the handle is closed below when it was made.
        let code = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, key.as_ptr(), &mut handle) };
        if code == ERROR_SUCCESS {
            // SAFETY: the handle came from RegCreateKeyW.
            unsafe { RegCloseKey(handle) };
        }
        code_strict(code)
    }

    fn delete_value(&self, key: &str, name: &str) -> io::Result<()> {
        let (key, name) = (wide(key), name_of(name));
        let name_ptr = if name.is_empty() {
            std::ptr::null()
        } else {
            name.as_ptr()
        };
        // SAFETY: null terminated strings.
        code(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name_ptr) })
    }

    fn delete_key(&self, key: &str) -> io::Result<()> {
        let key = wide(key);
        // SAFETY: a null terminated key name.
        let error = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
        // A key that still holds other things is the user's, so it stays.
        if error == ERROR_DIR_NOT_EMPTY {
            return Ok(());
        }
        code(error)
    }
}

fn code_strict(error: u32) -> io::Result<()> {
    if error == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error as i32))
    }
}

/// What a value or key held before a switch first touched it.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    Missing,
    Value(Value),
    /// For keys: whether it existed.
    Key(bool),
}

type Slot = (usize, String, String);

/// The record of what each touched value held before. Kept in LOCALAPPDATA so
/// that it survives a restart of the dock.
pub struct Record {
    path: PathBuf,
    saved: BTreeMap<Slot, Saved>,
}

impl Record {
    pub fn load(path: PathBuf) -> Self {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let saved = text.lines().filter_map(parse_line).collect();
        Self { path, saved }
    }

    fn save(&self) -> io::Result<()> {
        // An empty file means nothing is recorded. It is kept rather than removed.
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text: String = self
            .saved
            .iter()
            .map(|((id, key, name), saved)| {
                format!("{id}\t{key}\t{name}\t{}\n", encode_saved(saved))
            })
            .collect();
        std::fs::write(&self.path, text)
    }
}

fn encode_saved(saved: &Saved) -> String {
    match saved {
        Saved::Missing => "m".into(),
        Saved::Key(existed) => format!("k{}", u8::from(*existed)),
        Saved::Value(Value::Dword(number)) => format!("d{number}"),
        Saved::Value(Value::Text(text)) => format!("t{}", hex(text)),
    }
}

fn parse_line(line: &str) -> Option<(Slot, Saved)> {
    let mut parts = line.split('\t');
    let id = parts.next()?.parse().ok()?;
    let key = parts.next()?.to_owned();
    let name = parts.next()?.to_owned();
    let data = parts.next()?;
    let saved = match data.chars().next()? {
        'm' => Saved::Missing,
        'k' => Saved::Key(data.ends_with('1')),
        'd' => Saved::Value(Value::Dword(data[1..].parse().ok()?)),
        't' => Saved::Value(Value::Text(unhex(&data[1..])?)),
        _ => return None,
    };
    Some(((id, key, name), saved))
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

fn matches(reg: &dyn Registry, write: &Write) -> bool {
    match write.want {
        Want::Key => reg.key_exists(write.key),
        Want::Dword(n) => reg.value(write.key, write.name) == Some(Value::Dword(n)),
        Want::Text(t) => reg.value(write.key, write.name) == Some(Value::Text(t.into())),
    }
}

/// Whether the switch is on: every value it sets is set the way it asks.
pub fn is_on(reg: &dyn Registry, switch: &Switch) -> bool {
    switch.writes.iter().all(|write| matches(reg, write))
}

/// Turns the switch on. What was there before is recorded only the first time,
/// so turning on again never loses the original.
pub fn turn_on(reg: &dyn Registry, record: &mut Record, switch: &Switch) -> io::Result<()> {
    for write in switch.writes {
        let slot = (switch.id, write.key.to_owned(), write.name.to_owned());
        if let std::collections::btree_map::Entry::Vacant(entry) = record.saved.entry(slot) {
            let saved = match write.want {
                Want::Key => Saved::Key(reg.key_exists(write.key)),
                _ => reg
                    .value(write.key, write.name)
                    .map_or(Saved::Missing, Saved::Value),
            };
            entry.insert(saved);
        }
        match write.want {
            Want::Key => reg.create_key(write.key)?,
            Want::Dword(n) => reg.set(write.key, write.name, &Value::Dword(n))?,
            Want::Text(t) => reg.set(write.key, write.name, &Value::Text(t.into()))?,
        }
    }
    record.save()
}

/// Turns the switch off, putting back what was recorded. Values with no record
/// (set outside the panel) go back to Windows' default, which is absence.
pub fn turn_off(reg: &dyn Registry, record: &mut Record, switch: &Switch) -> io::Result<()> {
    for write in switch.writes.iter().rev() {
        let slot = (switch.id, write.key.to_owned(), write.name.to_owned());
        let saved = record.saved.remove(&slot);
        match (write.want, saved) {
            (Want::Key, Some(Saved::Key(true))) => {}
            (Want::Key, _) => reg.delete_key(write.key)?,
            (_, Some(Saved::Value(value))) => reg.set(write.key, write.name, &value)?,
            (_, _) => reg.delete_value(write.key, write.name)?,
        }
    }
    record.save()
}

/// The panel's rows: a header, then one switch per line.
fn rows(reg: &dyn Registry) -> Vec<Row> {
    let mut rows = vec![
        Row::Header {
            title: "Quiet Windows".to_owned(),
            icon: None,
        },
        Row::Rule,
    ];
    for switch in &SWITCHES {
        rows.push(Row::Item {
            id: switch.id,
            glyph: switch.glyph,
            label: switch.label.to_owned(),
            switch: Some(is_on(reg, switch)),
            danger: false,
            key: None,
        });
    }
    // Not one of the switches: it is for the whole PC, and needs permission.
    rows.push(Row::Rule);
    rows.push(Row::Item {
        id: UPDATES,
        glyph: "\u{E769}",
        label: "Pause updates for 5 weeks".to_owned(),
        switch: Some(updates::paused()),
        danger: false,
        key: None,
    });
    rows
}

fn record_path() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
    Ok(PathBuf::from(local).join("Tern").join("quiet-windows.txt"))
}

/// Shows the panel above the pointer. Each choice flips its switch and the panel
/// comes back with the new state, until it is dismissed.
pub fn open(look: Look) {
    let path = match record_path() {
        Ok(path) => path,
        Err(err) => return eprintln!("quiet windows: {err}"),
    };
    let mut record = Record::load(path);
    let reg = Current;
    loop {
        let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        // SAFETY: fills the point.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) };
        let chosen = menu::show(rows(&reg), look, (at.x, at.y));
        // Closes, to leave the screen to Windows' question.
        if chosen == UPDATES {
            return updates::set(!updates::paused());
        }
        let Some(switch) = SWITCHES.iter().find(|s| s.id == chosen) else {
            return;
        };
        let result = if is_on(&reg, switch) {
            turn_off(&reg, &mut record, switch)
        } else {
            turn_on(&reg, &mut record, switch)
        };
        if let Err(err) = result {
            eprintln!("could not change {}: {err}", switch.label);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use super::*;

    /// An in-memory registry: values by (key, name), and the keys that exist.
    #[derive(Default)]
    struct Fake {
        values: RefCell<HashMap<(String, String), Value>>,
        keys: RefCell<HashSet<String>>,
    }

    impl Registry for Fake {
        fn value(&self, key: &str, name: &str) -> Option<Value> {
            self.values
                .borrow()
                .get(&(key.to_owned(), name.to_owned()))
                .cloned()
        }
        fn key_exists(&self, key: &str) -> bool {
            self.keys.borrow().contains(key)
        }
        fn set(&self, key: &str, name: &str, value: &Value) -> io::Result<()> {
            self.keys.borrow_mut().insert(key.to_owned());
            self.values
                .borrow_mut()
                .insert((key.to_owned(), name.to_owned()), value.clone());
            Ok(())
        }
        fn create_key(&self, key: &str) -> io::Result<()> {
            self.keys.borrow_mut().insert(key.to_owned());
            Ok(())
        }
        fn delete_value(&self, key: &str, name: &str) -> io::Result<()> {
            self.values
                .borrow_mut()
                .remove(&(key.to_owned(), name.to_owned()));
            Ok(())
        }
        fn delete_key(&self, key: &str) -> io::Result<()> {
            let has_values = self.values.borrow().keys().any(|(k, _)| k == key);
            if !has_values {
                self.keys.borrow_mut().remove(key);
            }
            Ok(())
        }
    }

    fn record() -> Record {
        // Tests run in parallel, so each one gets a file of its own.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("tern-quiet-test-{}-{n}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Record::load(path)
    }

    fn switch(id: usize) -> &'static Switch {
        SWITCHES.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn absent_values_come_back_absent() {
        let reg = Fake::default();
        let mut rec = record();
        let widgets = switch(505);
        assert!(!is_on(&reg, widgets));
        turn_on(&reg, &mut rec, widgets).unwrap();
        assert!(is_on(&reg, widgets));
        turn_off(&reg, &mut rec, widgets).unwrap();
        assert!(!is_on(&reg, widgets));
        assert!(reg.value(EXPLORER, "TaskbarDa").is_none());
    }

    #[test]
    fn prior_values_come_back_exactly() {
        let reg = Fake::default();
        reg.set(EXPLORER, "TaskbarDa", &Value::Dword(1)).unwrap();
        let mut rec = record();
        let widgets = switch(505);
        turn_on(&reg, &mut rec, widgets).unwrap();
        // Turning on again keeps the first record.
        turn_on(&reg, &mut rec, widgets).unwrap();
        turn_off(&reg, &mut rec, widgets).unwrap();
        assert_eq!(reg.value(EXPLORER, "TaskbarDa"), Some(Value::Dword(1)));
    }

    #[test]
    fn text_prior_values_come_back() {
        let reg = Fake::default();
        reg.set(SEARCH, "BingSearchEnabled", &Value::Text("x\ty".into()))
            .unwrap();
        let mut rec = record();
        turn_on(&reg, &mut rec, switch(501)).unwrap();
        turn_off(&reg, &mut rec, switch(501)).unwrap();
        assert_eq!(
            reg.value(SEARCH, "BingSearchEnabled"),
            Some(Value::Text("x\ty".into()))
        );
    }

    #[test]
    fn lock_screen_switch_covers_all_three_values() {
        let reg = Fake::default();
        reg.set(DELIVERY, "RotatingLockScreenEnabled", &Value::Dword(1))
            .unwrap();
        let mut rec = record();
        let lock = switch(504);
        turn_on(&reg, &mut rec, lock).unwrap();
        assert!(is_on(&reg, lock));
        turn_off(&reg, &mut rec, lock).unwrap();
        assert_eq!(
            reg.value(DELIVERY, "RotatingLockScreenEnabled"),
            Some(Value::Dword(1))
        );
        assert!(
            reg.value(DELIVERY, "RotatingLockScreenOverlayEnabled")
                .is_none()
        );
    }

    #[test]
    fn classic_menu_removes_only_what_it_made() {
        let reg = Fake::default();
        // The parent key already holds something of the user's.
        reg.create_key(CLASSIC).unwrap();
        reg.set(CLASSIC, "Other", &Value::Dword(7)).unwrap();
        let mut rec = record();
        let classic = switch(507);
        turn_on(&reg, &mut rec, classic).unwrap();
        assert!(is_on(&reg, classic));
        turn_off(&reg, &mut rec, classic).unwrap();
        assert!(!is_on(&reg, classic));
        assert!(!reg.key_exists(CLASSIC_SERVER));
        assert!(reg.key_exists(CLASSIC));
    }

    #[test]
    fn classic_menu_removes_its_parent_when_it_made_it() {
        let reg = Fake::default();
        let mut rec = record();
        let classic = switch(507);
        turn_on(&reg, &mut rec, classic).unwrap();
        turn_off(&reg, &mut rec, classic).unwrap();
        assert!(!reg.key_exists(CLASSIC));
        assert!(!reg.key_exists(CLASSIC_SERVER));
    }

    #[test]
    fn record_survives_a_reload() {
        let reg = Fake::default();
        reg.set(EXPLORER, "TaskbarDa", &Value::Dword(1)).unwrap();
        let mut rec = record();
        turn_on(&reg, &mut rec, switch(505)).unwrap();
        let path = rec.path.clone();
        let mut again = Record::load(path);
        turn_off(&reg, &mut again, switch(505)).unwrap();
        assert_eq!(reg.value(EXPLORER, "TaskbarDa"), Some(Value::Dword(1)));
        assert!(Record::load(again.path.clone()).saved.is_empty());
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(unhex(&hex("a\tb\u{e9}")).unwrap(), "a\tb\u{e9}");
    }
}
