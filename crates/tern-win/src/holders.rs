//! Which programs are using a file or folder, and closing them.
//!
//! Three sources are combined. Asking each item which processes hold a handle
//! to it finds open files, and a program that is only sitting in a folder.
//! Looking through each process's memory finds files that are mapped or loaded
//! with no handle left open. The Restart Manager, which Windows installers use,
//! covers programs we may not look into; it is slow, so it is only asked about
//! files that seem busy. Anything locked with no program found is reported by
//! name, without an owner.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::c_void;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows::Wdk::Storage::FileSystem::{FILE_INFORMATION_CLASS, NtQueryInformationFile};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_MORE_DATA, ERROR_SHARING_VIOLATION, HANDLE, HWND,
    LPARAM, STATUS_INFO_LENGTH_MISMATCH, WIN32_ERROR, WPARAM,
};
use windows::Win32::Storage::FileSystem::FILE_READ_DATA;
use windows::Win32::Storage::FileSystem::FILE_WRITE_DATA;
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    QueryDosDeviceW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::Win32::System::Memory::{
    MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQueryEx,
};
use windows::Win32::System::ProcessStatus::GetMappedFileNameW;
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmCritical, RmEndSession, RmExplorer, RmGetList,
    RmRegisterResources, RmService, RmStartSession,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::wide;

#[derive(Debug, Clone)]
pub struct Holder {
    pub id: u32,
    pub name: String,
    /// The program's file, when Windows lets us ask. Used for its icon.
    pub program: Option<PathBuf>,
    /// Parts of Windows, which Tern will not close.
    pub protected: bool,
    /// Has a window that can be asked to close.
    pub closable: bool,
}

#[derive(Debug, Clone)]
pub struct Found {
    pub holders: Vec<Holder>,
    /// Some folder inside could not be read.
    pub partial: bool,
    /// Items that are locked although no program was found for them.
    pub stuck: Vec<PathBuf>,
}

/// How many files the Restart Manager is given at a time.
const BATCH: usize = 500;
/// How many locked items are named.
const STUCK: usize = 5;

/// Processes that are part of Windows.
const WINDOWS: [&str; 8] = [
    "csrss", "dwm", "explorer", "lsass", "services", "smss", "wininit", "winlogon",
];

/// Everything in and including `paths`, nearest first, and whether that was all.
fn walk(paths: &[PathBuf]) -> (Vec<(PathBuf, bool)>, bool) {
    let mut waiting: VecDeque<(PathBuf, bool)> =
        paths.iter().map(|p| (p.clone(), p.is_dir())).collect();
    let mut items = Vec::new();
    let mut whole = true;
    while let Some((path, is_dir)) = waiting.pop_front() {
        if is_dir {
            let Ok(listing) = std::fs::read_dir(&path) else {
                whole = false;
                items.push((path, is_dir));
                continue;
            };
            for item in listing {
                let Ok((item, kind)) = item.and_then(|i| Ok((i.path(), i.file_type()?))) else {
                    whole = false;
                    continue;
                };
                // A link is deleted by itself, not what it points to.
                if !kind.is_symlink() {
                    waiting.push_back((item, kind.is_dir()));
                }
            }
        }
        items.push((path, is_dir));
    }
    (items, whole)
}

/// Why opening `path` for `access` fails, if it does. Nothing is changed.
fn refusal(path: &Path, access: u32) -> Option<u32> {
    std::fs::OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .err()
        .and_then(|e| e.raw_os_error())
        .map(|code| code as u32)
}

/// Whether something refuses to let `path` be opened for deleting.
fn locked(path: &Path) -> bool {
    refusal(path, DELETE.0) == Some(ERROR_SHARING_VIOLATION.0)
}

/// Whether a file is worth asking the Restart Manager about. A running program
/// can be opened for deleting but not for writing.
fn busy(path: &Path) -> bool {
    let program = path.extension().is_some_and(|e| {
        ["exe", "dll", "sys"]
            .iter()
            .any(|p| e.eq_ignore_ascii_case(p))
    });
    locked(path) || program && refusal(path, FILE_WRITE_DATA.0) == Some(ERROR_SHARING_VIOLATION.0)
}

/// Where `path` is as the memory manager names it, such as
/// `\Device\HarddiskVolume3\folder`, in lower case.
fn device_path(path: &Path) -> Option<String> {
    let text = path.to_str()?.trim_end_matches('\\');
    if let Some(share) = text.strip_prefix(r"\\") {
        return Some(format!(r"\device\mup\{share}").to_lowercase());
    }
    let (drive, rest) = text.split_at_checked(2)?;
    let mut target = [0u16; 1024];
    // SAFETY: the name is a terminated string and the buffer is passed whole.
    let length =
        unsafe { QueryDosDeviceW(PCWSTR(wide(Path::new(drive)).as_ptr()), Some(&mut target)) };
    let target = &target[..length as usize];
    let end = target.iter().position(|&c| c == 0)?;
    let device = String::from_utf16_lossy(&target[..end]);
    Some(format!("{device}{rest}").to_lowercase())
}

/// Whether the process has anything under `targets` mapped into its memory.
fn has_mapped(id: u32, targets: &[String]) -> bool {
    // SAFETY: a handle opened only to look, closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, id) }) else {
        return false;
    };
    let mut at = 0usize;
    let mut last = 0usize;
    let mut found = false;
    let mut name = [0u16; 1024];
    while !found {
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the size given is that of the record written to.
        let written = unsafe {
            VirtualQueryEx(
                process,
                Some(at as *const c_void),
                &mut region,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if written == 0 {
            break;
        }
        let base = region.AllocationBase as usize;
        // One mapping is many regions; its name only needs reading once.
        if (region.Type == MEM_MAPPED || region.Type == MEM_IMAGE) && base != last {
            last = base;
            // SAFETY: the buffer is passed whole.
            let length = unsafe { GetMappedFileNameW(process, region.BaseAddress, &mut name) };
            let file = String::from_utf16_lossy(&name[..length as usize]).to_lowercase();
            found = targets.iter().any(|t| {
                file.strip_prefix(t)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
            });
        }
        let Some(next) = (region.BaseAddress as usize).checked_add(region.RegionSize) else {
            break;
        };
        at = next;
    }
    // SAFETY: closes the handle opened above.
    let _ = unsafe { CloseHandle(process) };
    found
}

/// Every running process and the name of its program.
fn processes() -> BTreeMap<u32, String> {
    let mut all = BTreeMap::new();
    // SAFETY: the snapshot is closed below, and the record says its own size.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return all;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            let name = &entry.szExeFile;
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            all.insert(entry.th32ProcessID, String::from_utf16_lossy(&name[..end]));
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    all
}

/// Whether anyone has `path` open, found by asking to have it to ourselves.
/// Much quicker than asking who, so only these are asked about.
fn open_elsewhere(path: &Path) -> bool {
    let alone = |access: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .err()
            .and_then(|e| e.raw_os_error())
            .map(|code| code as u32)
    };
    match alone(DELETE.0) {
        // Where we may not delete, we may still be able to tell by reading.
        Some(code) if code == ERROR_ACCESS_DENIED.0 => {
            alone(FILE_READ_DATA.0) == Some(ERROR_SHARING_VIOLATION.0)
        }
        code => code == Some(ERROR_SHARING_VIOLATION.0),
    }
}

/// Adds the processes holding a handle to `path`, which includes this one.
fn handles_on(path: &Path, into: &mut BTreeSet<u32>) {
    // Asking only for attributes gets in the way of nobody, and doesn't
    // download a cloud placeholder.
    let Ok(file) = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    else {
        return;
    };
    // A count, then that many process ids, all pointer sized.
    let mut buffer = vec![0usize; 64];
    loop {
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the handle is open, and the length given is the buffer's.
        let result = unsafe {
            NtQueryInformationFile(
                HANDLE(file.as_raw_handle()),
                &mut status,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
                // FileProcessIdsUsingFileInformation
                FILE_INFORMATION_CLASS(47),
            )
        };
        if result == STATUS_INFO_LENGTH_MISMATCH && buffer.len() < 1 << 16 {
            buffer.resize(buffer.len() * 4, 0);
            continue;
        }
        if result.0 >= 0 {
            let count = buffer[0] as u32 as usize;
            into.extend(buffer[1..].iter().take(count).map(|&id| id as u32));
        }
        return;
    }
}

fn program_of(id: u32) -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: a handle opened only to read the name, then closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        named.ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]).into())
}

/// A holder known only by its process id.
fn holder(id: u32, all: &BTreeMap<u32, String>) -> Holder {
    let program = program_of(id);
    // The process list still names what may not be opened.
    let stem = program
        .as_deref()
        .or_else(|| all.get(&id).map(Path::new))
        .and_then(Path::file_stem)
        .map(|s| s.to_string_lossy().into_owned());
    let windows = stem
        .as_deref()
        .is_some_and(|s| WINDOWS.iter().any(|w| s.eq_ignore_ascii_case(w)));
    Holder {
        id,
        protected: windows || id <= 4 || id == std::process::id(),
        name: stem.unwrap_or_else(|| "A program Windows won't name".into()),
        program,
        closable: false,
    }
}

fn check(code: WIN32_ERROR) -> std::io::Result<()> {
    if code.0 == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code.0 as i32))
    }
}

/// What the Restart Manager says is using `files`.
fn registered(files: &[&Path], all: &BTreeMap<u32, String>) -> std::io::Result<Vec<Holder>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let names: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
    let pointers: Vec<PCWSTR> = names.iter().map(|n| PCWSTR(n.as_ptr())).collect();
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let mut session = 0u32;
    // SAFETY: the key buffer has the size the call requires.
    check(unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) })?;
    let listed: std::io::Result<Vec<RM_PROCESS_INFO>> = (|| {
        // SAFETY: the names stay alive for the whole session.
        check(unsafe { RmRegisterResources(session, Some(&pointers), None, None) })?;
        let mut found = vec![RM_PROCESS_INFO::default(); 64];
        loop {
            let (mut needed, mut count, mut reasons) = (0u32, found.len() as u32, 0u32);
            // SAFETY: `count` says how many records fit and receives how many came.
            let code = unsafe {
                RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    Some(found.as_mut_ptr()),
                    &mut reasons,
                )
            };
            // More programs than there is room for: ask again with more.
            if code == ERROR_MORE_DATA && needed as usize >= found.len() {
                found.resize(needed as usize + 8, RM_PROCESS_INFO::default());
                continue;
            }
            check(code)?;
            found.truncate(count as usize);
            return Ok(found);
        }
    })();
    // SAFETY: ends the session opened above.
    let _ = unsafe { RmEndSession(session) };
    Ok(listed?
        .iter()
        .map(|info| {
            let end = info
                .strAppName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.strAppName.len());
            let kind = info.ApplicationType;
            let mut known = holder(info.Process.dwProcessId, all);
            known.protected |= kind == RmCritical || kind == RmExplorer || kind == RmService;
            if end > 0 {
                known.name = String::from_utf16_lossy(&info.strAppName[..end]);
            }
            known
        })
        .collect())
}

/// The programs using any of `paths`. Blocks, so call it off the UI thread.
pub fn find(paths: &[PathBuf]) -> std::io::Result<Found> {
    let (items, whole) = walk(paths);

    let mut ids = BTreeSet::new();
    for (path, _) in &items {
        if paths.contains(path) || open_elsewhere(path) {
            handles_on(path, &mut ids);
        }
    }
    // Our own look at each item counts too, so only the Restart Manager can
    // say whether this process really has something open.
    ids.remove(&std::process::id());

    let all = processes();
    let targets: Vec<String> = paths.iter().filter_map(|p| device_path(p)).collect();
    ids.extend(
        all.keys()
            .copied()
            .filter(|&id| id != std::process::id() && has_mapped(id, &targets)),
    );

    let files: Vec<&Path> = items
        .iter()
        .filter(|(path, is_dir)| !is_dir && (paths.contains(path) || busy(path)))
        .map(|(path, _)| path.as_path())
        .collect();
    let mut holders: Vec<Holder> = Vec::new();
    let mut failed = None;
    for batch in files.chunks(BATCH) {
        match registered(batch, &all) {
            Ok(more) => {
                for holder in more {
                    if holders.iter().all(|h| h.id != holder.id) {
                        holders.push(holder);
                    }
                }
            }
            Err(err) => failed = Some(err),
        }
    }
    for id in ids {
        if holders.iter().all(|h| h.id != id) {
            holders.push(holder(id, &all));
        }
    }
    let stuck: Vec<PathBuf> = if holders.is_empty() {
        items
            .iter()
            .filter(|(path, _)| locked(path))
            .map(|(path, _)| path.clone())
            .take(STUCK)
            .collect()
    } else {
        Vec::new()
    };
    // What the other ways showed is still worth telling.
    if let Some(err) = failed
        && holders.is_empty()
        && stuck.is_empty()
    {
        return Err(err);
    }
    let windowed = windowed();
    for holder in &mut holders {
        holder.closable = windowed.contains(&holder.id);
    }
    // The ones that can be closed come first.
    holders.sort_by_key(|h| (h.protected, h.name.to_lowercase(), h.id));
    Ok(Found {
        holders,
        partial: !whole,
        stuck,
    })
}

unsafe extern "system" fn note_owner(window: HWND, data: LPARAM) -> BOOL {
    // SAFETY: a window handed to us by EnumWindows, and the set `windowed`
    // passed, which outlives the call.
    unsafe {
        if IsWindowVisible(window).as_bool() {
            let mut owner = 0u32;
            GetWindowThreadProcessId(window, Some(&mut owner));
            (*(data.0 as *mut BTreeSet<u32>)).insert(owner);
        }
    }
    true.into()
}

/// The processes with a window on screen.
fn windowed() -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    let data = LPARAM((&raw mut ids) as isize);
    // SAFETY: the callback only touches the set, during this call.
    let _ = unsafe { EnumWindows(Some(note_owner), data) };
    ids
}

unsafe extern "system" fn ask_to_close(window: HWND, data: LPARAM) -> BOOL {
    let mut owner = 0u32;
    // SAFETY: a window handed to us by EnumWindows.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut owner));
        if owner == data.0 as u32 && IsWindowVisible(window).as_bool() {
            // A program with unsaved work will ask before it goes.
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    true.into()
}

/// Asks a program to close, the same as pressing its close button.
pub fn close(id: u32) {
    // SAFETY: the callback only uses the process id passed here.
    let _ = unsafe { EnumWindows(Some(ask_to_close), LPARAM(id as isize)) };
}

/// Ends a program at once. Anything unsaved in it is lost.
pub fn end(id: u32) -> windows::core::Result<()> {
    // SAFETY: a handle opened only to terminate, then closed.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, false, id)?;
        let result = TerminateProcess(process, 1);
        let _ = CloseHandle(process);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tern-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn sees_this_process_holding_a_file_and_protects_it() {
        let folder = scratch("held");
        let path = folder.join("a.txt");
        std::fs::write(&path, "x").unwrap();
        let open = std::fs::File::open(&path).unwrap();
        let holders = find(std::slice::from_ref(&path)).unwrap().holders;
        let me = holders.iter().find(|h| h.id == std::process::id()).unwrap();
        assert!(me.protected, "{me:?}");
        drop(open);
        assert!(
            find(std::slice::from_ref(&path))
                .unwrap()
                .holders
                .is_empty()
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn sees_a_program_sitting_in_a_folder() {
        let folder = scratch("cwd");
        let inner = folder.join("inner");
        std::fs::create_dir(&inner).unwrap();
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "pause"])
            .current_dir(&inner)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let found = find(std::slice::from_ref(&folder));
        child.kill().unwrap();
        child.wait().unwrap();
        let holders = found.unwrap().holders;
        let cmd = holders.iter().find(|h| h.id == child.id()).unwrap();
        assert!(!cmd.protected && cmd.program.is_some(), "{cmd:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Starts PowerShell on `script` and waits until it says it is ready.
    fn child_that(script: String) -> std::process::Child {
        use std::io::BufRead;
        let mut child = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!("{script}; 'ready'; Start-Sleep 60"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        child
    }

    #[test]
    fn sees_a_mapped_file_with_no_handle_left() {
        let folder = scratch("mapped");
        let path = folder.join("a.bin");
        std::fs::write(&path, [1u8; 4096]).unwrap();
        // The view outlives both the file handle and the mapping handle.
        let mut child = child_that(format!(
            "$f = [IO.File]::Open('{}', 'Open'); \
             $m = [IO.MemoryMappedFiles.MemoryMappedFile]::CreateFromFile(\
             $f, [NullString]::Value, 0, 'ReadWrite', 0, $false); \
             $v = $m.CreateViewAccessor(); $m.Dispose()",
            path.display()
        ));
        let found = find(std::slice::from_ref(&folder));
        child.kill().unwrap();
        child.wait().unwrap();
        let holders = found.unwrap().holders;
        assert!(holders.iter().any(|h| h.id == child.id()), "{holders:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn sees_a_program_running_from_past_the_first_batch() {
        let folder = scratch("deep");
        for i in 0..BATCH + 100 {
            std::fs::write(folder.join(format!("{i}.txt")), "").unwrap();
        }
        let inner = folder.join("inner");
        std::fs::create_dir(&inner).unwrap();
        let program = inner.join("waiter.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &program).unwrap();
        let mut child = std::process::Command::new(&program)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let found = find(std::slice::from_ref(&folder));
        child.kill().unwrap();
        child.wait().unwrap();
        let holders = found.unwrap().holders;
        assert!(holders.iter().any(|h| h.id == child.id()), "{holders:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Such a file can be deleted, but the folder it is in cannot be moved to
    /// the Recycle Bin while it is open.
    #[test]
    fn sees_an_open_file_that_allows_deleting_it() {
        let folder = scratch("shared");
        let path = folder.join("log.txt");
        std::fs::write(&path, "x").unwrap();
        let mut child = child_that(format!(
            "$f = [IO.File]::Open('{}', 'Open', 'Read', 'ReadWrite, Delete')",
            path.display()
        ));
        let found = find(std::slice::from_ref(&folder));
        child.kill().unwrap();
        child.wait().unwrap();
        let holders = found.unwrap().holders;
        assert!(holders.iter().any(|h| h.id == child.id()), "{holders:?}");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn lists_more_programs_than_the_first_request_holds() {
        let folder = scratch("crowd");
        let path = folder.join("a.txt");
        std::fs::write(&path, "x").unwrap();
        let children: Vec<_> = (0..70)
            .map(|_| {
                std::process::Command::new("cmd")
                    .args(["/c", "pause"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::fs::File::open(&path).unwrap())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let found = find(std::slice::from_ref(&path));
        let ids: Vec<u32> = children.iter().map(|c| c.id()).collect();
        for mut child in children {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        let holders = found.unwrap().holders;
        assert!(ids.iter().all(|id| holders.iter().any(|h| h.id == *id)));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
