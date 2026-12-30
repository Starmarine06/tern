//! The quick links menu: Win+X, and a right-click on the dock's Start button.
//! It lists what Windows 11's Win+X menu does, drawn by menu.rs like the dock's
//! other menus. Letter keys choose a row, and the arrows and Enter work too.

use std::path::PathBuf;
use std::process::Command;
use std::ptr::null;

use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL,
};

use crate::look::Look;
use crate::menu::{self, Row};
use crate::tray;

/// Stops the shutdown and sleep commands from flashing a console.
const NO_WINDOW: u32 = 0x0800_0000;

/// The Win+X entries in Windows' order, with a rule where a group starts.
const MAIN: [Entry; 18] = [
    Entry::new(1, "\u{E71D}", "Installed apps", 'F', false),
    Entry::new(2, "\u{E9F5}", "Mobility Center", 'B', false),
    Entry::new(3, "\u{E7E8}", "Power Options", 'O', false),
    Entry::new(4, "\u{E7BA}", "Event Viewer", 'V', false),
    Entry::new(5, "\u{E946}", "System", 'Y', false),
    Entry::new(6, "\u{E7F8}", "Device Manager", 'M', false),
    Entry::new(7, "\u{E968}", "Network Connections", 'N', false),
    Entry::new(8, "\u{E7C3}", "Disk Management", 'K', false),
    Entry::new(9, "\u{E7EF}", "Computer Management", 'G', false),
    Entry::new(10, "\u{E756}", "Terminal", 'I', true),
    Entry::new(11, "\u{E756}", "Terminal (Admin)", 'A', false),
    Entry::new(12, "\u{E9D9}", "Task Manager", 'T', false),
    Entry::new(13, "\u{E713}", "Settings", 'C', false),
    Entry::new(14, "\u{E8B7}", "File Explorer", 'E', true),
    Entry::new(15, "\u{E721}", "Search", 'S', false),
    Entry::new(16, "\u{E768}", "Run", 'R', false),
    Entry::new(17, "\u{E7E8}", "Shut down or sign out", 'U', true),
    Entry::new(18, "\u{E7F4}", "Desktop", 'D', true),
];

/// The submenu of "Shut down or sign out".
pub const LEAVE: [Entry; 4] = [
    Entry::new(101, "\u{E77B}", "Sign out", 'I', false),
    Entry::new(102, "\u{E7E8}", "Shut down", 'U', false),
    Entry::new(103, "\u{E777}", "Restart", 'R', false),
    Entry::new(104, "\u{E708}", "Sleep", 'S', false),
];

/// The id of "Shut down or sign out" in the main menu.
const LEAVE_ID: usize = 17;

pub struct Entry {
    pub id: usize,
    glyph: &'static str,
    pub label: &'static str,
    key: char,
    /// A rule is drawn above the entry.
    rule: bool,
}

impl Entry {
    const fn new(
        id: usize,
        glyph: &'static str,
        label: &'static str,
        key: char,
        rule: bool,
    ) -> Self {
        Self {
            id,
            glyph,
            label,
            key,
            rule,
        }
    }
}

/// What choosing an entry does.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Opens a file, a shell address or a console tool through the shell.
    Shell {
        verb: &'static str,
        file: &'static str,
        params: &'static str,
    },
    /// Windows Terminal, or PowerShell if Windows Terminal is not there.
    Terminal { admin: bool },
    /// Tern's own file manager, next to this program.
    Files,
    /// The dock's search.
    Search,
    /// Minimises everything, as the dock's own button does.
    Desktop,
    /// Runs a program with the arguments, without a window.
    Command {
        program: &'static str,
        args: &'static [&'static str],
    },
}

fn plan(id: usize) -> Option<Step> {
    let shell = |file, params| Step::Shell {
        verb: "open",
        file,
        params,
    };
    Some(match id {
        1 => shell("ms-settings:appsfeatures", ""),
        2 => shell("mblctr.exe", ""),
        3 => shell("control.exe", "powercfg.cpl"),
        4 => shell("eventvwr.msc", ""),
        5 => shell("ms-settings:about", ""),
        6 => shell("devmgmt.msc", ""),
        7 => shell("ncpa.cpl", ""),
        8 => shell("diskmgmt.msc", ""),
        9 => shell("compmgmt.msc", ""),
        10 => Step::Terminal { admin: false },
        11 => Step::Terminal { admin: true },
        12 => shell("taskmgr.exe", ""),
        13 => shell("ms-settings:", ""),
        14 => Step::Files,
        15 => Step::Search,
        16 => shell(
            "explorer.exe",
            "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}",
        ),
        18 => Step::Desktop,
        101 => Step::Command {
            program: "shutdown.exe",
            args: &["/l"],
        },
        102 => Step::Command {
            program: "shutdown.exe",
            args: &["/s", "/t", "0"],
        },
        103 => Step::Command {
            program: "shutdown.exe",
            args: &["/r", "/t", "0"],
        },
        104 => Step::Command {
            program: "rundll32.exe",
            args: &["powrprof.dll,SetSuspendState", "0,1,0"],
        },
        _ => return None,
    })
}

/// The rows of a menu, with the rules between groups.
fn rows(entries: &[Entry]) -> Vec<Row> {
    let mut rows = Vec::new();
    for entry in entries {
        if entry.rule {
            rows.push(Row::Rule);
        }
        rows.push(menu::keyed(entry.id, entry.glyph, entry.label, entry.key));
    }
    rows
}

/// Shows the menu at a point and does what is chosen. Returns nothing; the menu
/// is gone when it returns.
fn open(anchor: (i32, i32)) {
    let look: Look = Look::load();
    match menu::show(rows(&MAIN), look, anchor) {
        LEAVE_ID => {
            let chosen = menu::show(rows(&LEAVE), look, anchor);
            perform(chosen);
        }
        chosen => perform(chosen),
    }
}

pub fn perform(id: usize) {
    let Some(step) = plan(id) else {
        return;
    };
    match step {
        Step::Shell { verb, file, params } => {
            shell(verb, file, params);
        }
        Step::Terminal { admin } => {
            let verb = if admin { "runas" } else { "open" };
            if !shell(verb, "wt.exe", "") {
                shell(verb, "powershell.exe", "");
            }
        }
        Step::Files => {
            if let Ok(exe) = std::env::current_exe() {
                let tern: PathBuf = exe.with_file_name("tern.exe");
                shell("open", &tern.to_string_lossy(), "");
            }
        }
        Step::Search => crate::dock::search(),
        Step::Desktop => crate::dock::show_desktop(),
        Step::Command { program, args } => {
            use std::os::windows::process::CommandExt;
            let _ = Command::new(program)
                .args(args)
                .creation_flags(NO_WINDOW)
                .spawn();
        }
    }
}

/// Opens through the shell, as if double clicked. True if it opened.
fn shell(verb: &str, file: &str, params: &str) -> bool {
    let verb = tray::wide(verb);
    let file = tray::wide(file);
    let params = (!params.is_empty()).then(|| tray::wide(params));
    // Lets what opens take the front, as the dock's own launches do.
    // SAFETY: any process may be named; -1 means whichever asks.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    // SAFETY: each string is null terminated and lives across the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ref().map_or(null(), |p| p.as_ptr()),
            null(),
            SW_SHOWNORMAL,
        )
    };
    result as isize > 32
}

/// Opened by Win+X or a right-click on Start, over the dock's Start button. Win+X
/// comes from the keyboard hook on its own thread, so the hook stays quick.
pub fn from_start() {
    open(crate::dock::start_at());
}

#[cfg(test)]
mod tests {
    use super::*;

    const LABELS: [&str; 18] = [
        "Installed apps",
        "Mobility Center",
        "Power Options",
        "Event Viewer",
        "System",
        "Device Manager",
        "Network Connections",
        "Disk Management",
        "Computer Management",
        "Terminal",
        "Terminal (Admin)",
        "Task Manager",
        "Settings",
        "File Explorer",
        "Search",
        "Run",
        "Shut down or sign out",
        "Desktop",
    ];

    #[test]
    fn the_entries_are_windows_eleven_s_in_its_order() {
        let labels: Vec<&str> = MAIN.iter().map(|e| e.label).collect();
        assert_eq!(labels, LABELS);
    }

    #[test]
    fn every_entry_does_something_and_ids_and_letters_are_unique() {
        let all: Vec<&Entry> = MAIN.iter().chain(LEAVE.iter()).collect();
        let mut ids: Vec<usize> = all.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        // Within each menu the letters must not clash; across the two they may.
        for menu in [&MAIN[..], &LEAVE[..]] {
            let mut letters: Vec<char> = menu.iter().map(|e| e.key).collect();
            letters.sort_unstable();
            letters.dedup();
            assert_eq!(letters.len(), menu.len());
        }
        for entry in &all {
            if entry.id != LEAVE_ID {
                assert!(plan(entry.id).is_some(), "no action for {}", entry.label);
            }
        }
    }

    #[test]
    fn the_submenu_is_reached_from_the_shut_down_entry() {
        assert_eq!(MAIN[LEAVE_ID - 1].label, "Shut down or sign out");
        assert_eq!(plan(LEAVE_ID), None);
    }

    #[test]
    fn file_explorer_opens_tern_and_terminal_has_an_admin_form() {
        assert_eq!(plan(14), Some(Step::Files));
        assert_eq!(plan(11), Some(Step::Terminal { admin: true }));
        assert_eq!(plan(10), Some(Step::Terminal { admin: false }));
    }

    #[test]
    fn rules_mark_the_groups() {
        let built = rows(&MAIN);
        let rules = built.iter().filter(|r| matches!(r, Row::Rule)).count();
        assert_eq!(rules, 4);
        assert_eq!(built.len(), 18 + 4);
    }
}
