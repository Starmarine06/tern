//! The parts of Explorer that Windows lets any program reuse: the file operation
//! engine, the file clipboard and the right-click menu.

pub mod apps;
pub mod chrome;
pub mod clipboard;
pub mod defaults;
pub mod dnd;
pub mod ghost;
pub mod holders;
pub mod hotkey;
pub mod locale;
pub mod logon;
pub mod menu;
pub mod namespace;
pub mod network;
pub mod notices;
pub mod ops;
pub mod outputs;
pub mod previewer;
pub mod radios;
pub mod reveal;
pub mod screen;
pub mod shell;
pub mod thumbs;
pub mod wifi;

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
