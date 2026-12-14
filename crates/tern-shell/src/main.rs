//! Prototype: run Windows with Explorer's taskbar hidden.
//!
//!   tern-shell [seconds]   hide the taskbar (default 60 seconds), then restore it
//!   tern-shell --restore   put the taskbar back right now

mod taskbar;

use std::io::{self, BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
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
    println!("Taskbar hidden for {seconds} s. To get it back early, close this window.");
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut reshown = 0;
    while Instant::now() < end {
        sleep(Duration::from_millis(100));
        reshown += taskbar::keep_hidden();
    }
    println!("Explorer brought the taskbar back {reshown} times; each time it was hidden again.");
    taskbar::restore()
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--restore"] => taskbar::restore(),
        ["--watch", pid] => watch(pid.parse().map_err(io::Error::other)?),
        [] => run(60),
        [seconds] => run(seconds.parse().map_err(io::Error::other)?),
        _ => Err(io::Error::other("usage: tern-shell [seconds | --restore]")),
    }
}
