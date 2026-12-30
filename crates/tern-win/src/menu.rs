//! Explorer's right-click menu, including Open with, Send to, Properties and
//! whatever other programs have added to it.
//!
//! It runs on its own long-lived thread: the menu has its own message loop, and
//! dialogs such as Properties close if the thread that opened them ends.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IShellFolder, SHBindToParent,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos,
    GetMessageW, MSG, PostThreadMessageW, RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WNDCLASSW, WS_POPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR, PSTR, Result, w};

use crate::wide;

/// Commands the file window has to carry out itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chosen {
    /// Open a folder here instead of in an Explorer window.
    Open,
    Rename,
    /// Windows did it, or the menu was closed.
    Done,
}

struct Request {
    items: Vec<PathBuf>,
    /// Set when the single item is a folder, so "Open" comes back to us.
    folder: bool,
    reply: Box<dyn FnOnce(std::result::Result<Chosen, String>) + Send>,
}

pub struct Menu {
    send: Sender<Request>,
    thread: u32,
}

impl Menu {
    pub fn new() -> Option<Self> {
        let (send, requests) = channel();
        let (ready, started) = channel();
        std::thread::spawn(move || serve(&requests, &ready));
        let thread = started.recv().ok()?;
        Some(Self { send, thread })
    }

    /// Shows the menu at the mouse pointer. All items must be in the same folder.
    pub fn show(
        &self,
        items: Vec<PathBuf>,
        folder: bool,
        reply: impl FnOnce(std::result::Result<Chosen, String>) + Send + 'static,
    ) {
        let request = Request {
            items,
            folder,
            reply: Box::new(reply),
        };
        if self.send.send(request).is_ok() {
            // SAFETY: wakes the menu thread's message loop; no pointers are passed.
            let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
        }
    }
}

thread_local! {
    /// The open menu, so submenus such as "Open with" can fill themselves in.
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if matches!(
        message,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) {
        let handled = ACTIVE.with(|active| {
            let menu = active.borrow().clone()?;
            // SAFETY: forwarding the message exactly as Windows delivered it.
            unsafe {
                if let Ok(menu) = menu.cast::<IContextMenu3>() {
                    let mut result = LRESULT(0);
                    menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result))
                        .ok()?;
                    Some(result)
                } else {
                    menu.cast::<IContextMenu2>()
                        .ok()?
                        .HandleMenuMsg(message, wparam, lparam)
                        .ok()?;
                    Some(LRESULT(0))
                }
            }
        });
        if let Some(result) = handled {
            return result;
        }
    }
    // SAFETY: the default handling for our own window.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn create_window() -> Result<HWND> {
    let class = w!("TernMenuHost");
    // SAFETY: the class name is a constant and the procedure has the right signature.
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            lpszClassName: class,
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            class,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
    }
}

fn serve(requests: &Receiver<Request>, ready: &Sender<u32>) {
    // SAFETY: OLE stays initialised for the life of this thread, which is needed
    // for Cut and Copy from the menu.
    let window = unsafe { OleInitialize(None).and_then(|()| create_window()) };
    let Ok(window) = window else { return };
    // SAFETY: no arguments.
    if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    warm(window);
    let mut message = MSG::default();
    // SAFETY: a standard message loop on the thread that owns the window.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.hwnd.is_invalid() && message.message == WM_APP {
            while let Ok(request) = requests.try_recv() {
                let result = popup(window, &request).map_err(|err| err.message());
                (request.reply)(result);
            }
            continue;
        }
        // SAFETY: the message came from GetMessageW.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Builds a file's menu and a folder's once and throws them away. The first one
/// loads every program's additions, which can take over a second; done here,
/// nobody waits for it.
fn warm(window: HWND) {
    let windows = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()));
    for item in [windows.join("win.ini"), windows] {
        let Ok(menu) = context_menu(window, &[item]) else {
            continue;
        };
        // SAFETY: the handle is made and destroyed here.
        unsafe {
            if let Ok(handle) = CreatePopupMenu() {
                let _ = menu.QueryContextMenu(handle, 0, 1, 0x7FFF, CMF_NORMAL);
                let _ = DestroyMenu(handle);
            }
        }
    }
}

/// An item id list from the shell, freed when dropped.
struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        // SAFETY: allocated by SHParseDisplayName and freed once.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn context_menu(window: HWND, items: &[PathBuf]) -> Result<IContextMenu> {
    let mut full = Vec::new();
    for path in items {
        let path = wide(path);
        let mut pidl = std::ptr::null_mut();
        // SAFETY: the path is null terminated; `pidl` receives an allocation we own.
        unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut pidl, 0, None)? };
        full.push(Pidl(pidl));
    }
    let mut children = Vec::new();
    let mut parent: Option<IShellFolder> = None;
    for pidl in &full {
        let mut child = std::ptr::null_mut();
        // SAFETY: `child` points into `pidl`, which lives until the end of this function.
        let folder: IShellFolder = unsafe { SHBindToParent(pidl.0, Some(&mut child))? };
        children.push(child.cast_const());
        parent.get_or_insert(folder);
    }
    let parent = parent.ok_or_else(windows::core::Error::empty)?;
    // SAFETY: every child id belongs to `parent`, since the items share a folder.
    unsafe { parent.GetUIObjectOf(window, &children, None) }
}

fn verb(menu: &IContextMenu, offset: usize) -> String {
    let mut name = [0u16; 64];
    // SAFETY: with GCS_VERBW the buffer is treated as UTF-16 of the given length.
    let got = unsafe {
        menu.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            PSTR(name.as_mut_ptr().cast()),
            name.len() as u32,
        )
    };
    if got.is_err() {
        return String::new();
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..len])
}

fn popup(window: HWND, request: &Request) -> Result<Chosen> {
    const FIRST: u32 = 1;
    let menu = context_menu(window, &request.items)?;
    // SAFETY: `handle` is destroyed before returning, and every pointer handed
    // to the shell outlives its call.
    unsafe {
        let handle = CreatePopupMenu()?;
        let mut flags = CMF_NORMAL | CMF_CANRENAME;
        if GetKeyState(i32::from(VK_SHIFT.0)) < 0 {
            flags |= CMF_EXTENDEDVERBS;
        }
        menu.QueryContextMenu(handle, 0, FIRST, 0x7FFF, flags)
            .ok()?;
        let mut at = POINT::default();
        GetCursorPos(&mut at)?;
        ACTIVE.with(|active| *active.borrow_mut() = Some(menu.clone()));
        // Without this the menu would not close when clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON).0;
        let id = TrackPopupMenuEx(handle, flags, at.x, at.y, window, None).0 as u32;
        ACTIVE.with(|active| active.borrow_mut().take());
        let _ = DestroyMenu(handle);
        if id < FIRST {
            return Ok(Chosen::Done);
        }
        let offset = (id - FIRST) as usize;
        match verb(&menu, offset).as_str() {
            "rename" => return Ok(Chosen::Rename),
            "open" if request.folder => return Ok(Chosen::Open),
            _ => {}
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            hwnd: window,
            // A command number is passed in place of a verb name.
            lpVerb: PCSTR(offset as *const u8),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: at,
            ..Default::default()
        };
        menu.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>())?;
    }
    Ok(Chosen::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetMenuItemCount, GetMenuItemID, SendMessageW, WM_CANCELMODE,
    };

    fn temp_file() -> PathBuf {
        let path = std::env::temp_dir().join(format!("tern-menu-{}.txt", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        path
    }

    /// Asks Windows for a file's menu, then shows it and closes it again.
    #[test]
    fn windows_supplies_explorers_menu_and_it_opens() {
        let file = temp_file();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // SAFETY: OLE and the window live on this scoped thread only.
                unsafe {
                    OleInitialize(None).unwrap();
                    let window = create_window().unwrap();
                    let menu = context_menu(window, std::slice::from_ref(&file)).unwrap();
                    let handle = CreatePopupMenu().unwrap();
                    menu.QueryContextMenu(handle, 0, 1, 0x7FFF, CMF_CANRENAME)
                        .ok()
                        .unwrap();
                    let verbs: Vec<String> = (0..GetMenuItemCount(Some(handle)))
                        .map(|i| GetMenuItemID(handle, i))
                        .filter(|&id| id != 0 && id != u32::MAX)
                        .map(|id| verb(&menu, id as usize - 1).to_lowercase())
                        .collect();
                    DestroyMenu(handle).unwrap();
                    for wanted in ["cut", "copy", "delete", "rename", "properties"] {
                        assert!(verbs.iter().any(|v| v == wanted), "{wanted} in {verbs:?}");
                    }
                }
            });
        });

        let host = Menu::new().unwrap();
        let (tx, rx) = channel();
        host.show(vec![file.clone()], false, move |r| tx.send(r).unwrap());
        std::thread::sleep(Duration::from_secs(1));
        assert!(rx.try_recv().is_err(), "the menu should still be open");
        // SAFETY: the class name is constant; a stale handle would be harmless.
        unsafe {
            let window = FindWindowW(w!("TernMenuHost"), None).unwrap();
            SendMessageW(window, WM_CANCELMODE, None, None);
        }
        let reply = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(reply, Ok(Chosen::Done));
        std::fs::remove_file(file).unwrap();
    }
}
