//! Prototype: run Windows with Explorer's taskbar hidden.
//!
//!   tern-shell [seconds]   hide the taskbar (default 60 seconds), then restore it
//!   tern-shell --restore   put the taskbar back right now
//!   tern-shell --tray [seconds]   show the notification area icons, clickable
//!   tern-shell --dock [seconds]   the dock in place of the taskbar, until quit
//!   tern-shell --quit             close a running dock
//!
//! It is built without a console of its own, so the dock can start at sign-in
//! without a window appearing. From a terminal it still writes there.

#![windows_subsystem = "windows"]

mod calendar;
mod dock;
mod extras;
mod look;
mod menu;
mod motion;
mod noticepanel;
mod paint;
mod panel;
mod pins;
mod place;
mod preview;
mod quicklinks;
mod quickpanel;
mod quiet;
mod selfupdate;
mod signin;
mod snap;
mod startmenu;
mod strip;
mod taskbar;
mod taskview;
mod themepanel;
mod themes;
mod tiles;
mod toggles;
mod tray;
mod updates;
mod welcome;
mod wifipanel;
mod winkey;

use std::io::{self, BufRead, BufReader, Write};
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// Waits for the main process to end for any reason, then restores the taskbar.
fn watch(pid: u32) -> io::Result<()> {
    // SAFETY: opening a process for waiting only; the handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    wait_for_earlier_watchdog();
    // Tells the parent it is now safe to hide anything.
    println!("ready");
    io::stdout().flush()?;
    // SAFETY: `process` is a valid handle owned by this function.
    unsafe {
        WaitForSingleObject(process, INFINITE);
        CloseHandle(process);
    }
    taskbar::restore()
}

/// One watchdog at a time. Without this, the last run's can restore the taskbar
/// after the next run has hidden it, and both bars then hold screen space.
fn wait_for_earlier_watchdog() {
    let name: Vec<u16> = "Local\\TernShellWatch\0".encode_utf16().collect();
    // SAFETY: the name is null terminated. The mutex is deliberately held until
    // this process ends, which passes it to the next.
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if !mutex.is_null() {
            WaitForSingleObject(mutex, 30_000);
        }
    }
}

fn start_watchdog() -> io::Result<()> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--watch", &std::process::id().to_string()])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        BufReader::new(out).read_line(&mut line)?;
    }
    if line.trim() != "ready" {
        return Err(io::Error::other("the watchdog did not start"));
    }
    Ok(())
}

fn another_copy_is_running() -> bool {
    let name: Vec<u16> = "Local\\TernShell\0".encode_utf16().collect();
    // SAFETY: the name is null terminated. The handle is deliberately kept until exit.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        GetLastError() == ERROR_ALREADY_EXISTS
    }
}

fn run(seconds: u64) -> io::Result<()> {
    if another_copy_is_running() {
        return Err(io::Error::other("tern-shell is already running"));
    }
    // Never hide anything without something in place to bring it back.
    start_watchdog()?;
    taskbar::hide()?;
    println!("Taskbar hidden for {seconds} s. `tern-shell --restore` brings it back early.");
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut reshown = 0;
    while Instant::now() < end {
        sleep(Duration::from_millis(100));
        reshown += taskbar::keep_hidden();
    }
    println!("Explorer brought the taskbar back {reshown} times; each time it was hidden again.");
    taskbar::restore()
}

const USAGE: &str = "usage: tern-shell [--dock [seconds] | --themes | --update | --hide-test | --restore | --quit | --tray [seconds]]";

fn seconds(text: &str) -> io::Result<u64> {
    text.parse().map_err(|_| {
        io::Error::other(format!(
            "\"{text}\" is not an option or a number of seconds\n{USAGE}"
        ))
    })
}

fn dock(seconds: Option<u64>) -> io::Result<()> {
    if another_copy_is_running() {
        return Err(io::Error::other("tern-shell is already running"));
    }
    // At sign-in Explorer may not have made its taskbar yet.
    taskbar::wait(Duration::from_secs(60));
    // Never hide anything without something in place to bring it back.
    start_watchdog()?;
    strip::sharp_text();
    taskbar::hide()?;
    winkey::start();
    selfupdate::start();
    let shown = dock::run(seconds);
    taskbar::restore()?;
    shown
}

fn start(args: &[&str]) -> io::Result<()> {
    match args {
        // The way out when something is wrong, so it must not come back by itself.
        ["--restore"] => {
            dock::quit();
            taskbar::restore()?;
            signin::set(false)?;
            let mut look = look::Look::load();
            look.signin = false;
            look.save()
        }
        [] | ["--dock"] => dock(None),
        ["--dock", time] => dock(Some(seconds(time)?)),
        ["--quit"] => {
            dock::quit();
            Ok(())
        }
        ["--watch", pid] => watch(pid.parse().map_err(io::Error::other)?),
        // For the file window's settings, to open the editor on the dock.
        ["--themes"] => {
            if dock::ask_for_themes() {
                Ok(())
            } else {
                Err(io::Error::other("the dock is not running"))
            }
        }
        // Looks for a newer release and offers it, dock or no dock.
        ["--update"] => {
            strip::sharp_text();
            selfupdate::check_now();
            Ok(())
        }
        ["--tray"] => tray::watch(300),
        ["--tray", time] => tray::watch(seconds(time)?),
        ["--hide-test"] => run(60),
        [time] => run(seconds(time)?),
        _ => Err(io::Error::other(USAGE)),
    }
}

fn main() -> ExitCode {
    // SAFETY: fails harmlessly when there is no terminal to write to.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match start(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
