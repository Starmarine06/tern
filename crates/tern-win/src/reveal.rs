//! "Show in folder". Browsers and other programs call
//! `SHOpenFolderAndSelectItems`, which looks for a window in Windows' list of
//! open folders and asks it to select the file. This puts our window in that
//! list and answers what gets asked of it, in this order: the old browser
//! interface, its window handle, its "document", and the document's folder view,
//! which is then told what to select.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{
    E_NOTIMPL, HWND, LPARAM, RECT, SHANDLE_PTR, VARIANT_BOOL, VARIANT_TRUE,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl,
    IServiceProvider, IServiceProvider_Impl, ITypeInfo,
};
use windows::Win32::System::Ole::IOleWindow_Impl;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT, VariantClear};
use windows::Win32::UI::Controls::LPFNSVADDPROPSHEETPAGE;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    _SVGIO, FOLDERSETTINGS, ILCombine, ILFree, ILGetSize, IShellBrowser, IShellView,
    IShellView_Impl, IShellWindows, IWebBrowser_Impl, IWebBrowserApp, IWebBrowserApp_Impl,
    SHGetPathFromIDListEx, SHParseDisplayName, SWC_BROWSER, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::MSG;
use windows::core::{
    BOOL, BSTR, GUID, HRESULT, IUnknownImpl, Interface, PCWSTR, Ref, Result, implement,
};

use crate::wide;

/// Flags that come with a request to select, as Windows defines them.
pub const SELECT: u32 = 0x1;
pub const EDIT: u32 = 0x3;
pub const DESELECT_OTHERS: u32 = 0x4;

/// The service under which an Explorer window hands out its file view.
const SID_SFOLDER_VIEW: GUID = GUID::from_u128(0xcde725b0_ccc9_4519_917e_325d72fab4ce);

/// One item another program asked us to select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub path: PathBuf,
    pub flags: u32,
}

/// The folder on screen as Windows identifies it. Null for pages that aren't one.
#[derive(Default)]
struct Shown(Mutex<usize>);

impl Shown {
    fn set(&self, id: *mut ITEMIDLIST) {
        let Ok(mut held) = self.0.lock() else { return };
        // SAFETY: what is held is null or an id list this struct owns.
        unsafe { ILFree(Some(*held as *const ITEMIDLIST)) };
        *held = id as usize;
    }

    /// The full path of a child of the folder on screen.
    fn child(&self, child: *const ITEMIDLIST) -> Option<PathBuf> {
        let held = self.0.lock().ok()?;
        if *held == 0 || child.is_null() {
            return None;
        }
        // SAFETY: both are valid id lists; the result is freed below.
        unsafe {
            let full = ILCombine(Some(*held as *const ITEMIDLIST), Some(child));
            let mut path = [0u16; 1024];
            let found = SHGetPathFromIDListEx(full, &mut path, Default::default()).as_bool();
            ILFree(Some(full));
            let len = path.iter().position(|&c| c == 0)?;
            found.then(|| PathBuf::from(String::from_utf16_lossy(&path[..len])))
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.set(std::ptr::null_mut());
    }
}

type Ask = Arc<dyn Fn(Wanted) + Send + Sync>;

#[implement(IWebBrowserApp, IServiceProvider)]
struct Browser {
    window: isize,
    shown: Arc<Shown>,
    ask: Ask,
}

#[implement(IShellView)]
struct View {
    window: isize,
    shown: Arc<Shown>,
    ask: Ask,
}

fn no<T>() -> Result<T> {
    Err(E_NOTIMPL.into())
}

fn handle(window: isize) -> HWND {
    HWND(window as *mut _)
}

impl IDispatch_Impl for Browser_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        no()
    }
    fn GetIDsOfNames(
        &self,
        _: *const GUID,
        _: *const PCWSTR,
        _: u32,
        _: u32,
        _: *mut i32,
    ) -> Result<()> {
        no()
    }
    fn Invoke(
        &self,
        _: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        no()
    }
}

// Windows checks for this old browser interface before anything else. Only the
// window handle and visibility mean anything here.
impl IWebBrowser_Impl for Browser_Impl {
    fn GoBack(&self) -> Result<()> {
        no()
    }
    fn GoForward(&self) -> Result<()> {
        no()
    }
    fn GoHome(&self) -> Result<()> {
        no()
    }
    fn GoSearch(&self) -> Result<()> {
        no()
    }
    fn Navigate(
        &self,
        _: &BSTR,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
        _: *const VARIANT,
    ) -> Result<()> {
        no()
    }
    fn Refresh(&self) -> Result<()> {
        no()
    }
    fn Refresh2(&self, _: *const VARIANT) -> Result<()> {
        no()
    }
    fn Stop(&self) -> Result<()> {
        no()
    }
    fn Application(&self) -> Result<IDispatch> {
        no()
    }
    fn Parent(&self) -> Result<IDispatch> {
        no()
    }
    fn Container(&self) -> Result<IDispatch> {
        no()
    }
    fn Document(&self) -> Result<IDispatch> {
        let me: IWebBrowserApp = self.to_interface();
        me.cast()
    }
    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn Type(&self) -> Result<BSTR> {
        no()
    }
    fn Left(&self) -> Result<i32> {
        no()
    }
    fn SetLeft(&self, _: i32) -> Result<()> {
        no()
    }
    fn Top(&self) -> Result<i32> {
        no()
    }
    fn SetTop(&self, _: i32) -> Result<()> {
        no()
    }
    fn Width(&self) -> Result<i32> {
        no()
    }
    fn SetWidth(&self, _: i32) -> Result<()> {
        no()
    }
    fn Height(&self) -> Result<i32> {
        no()
    }
    fn SetHeight(&self, _: i32) -> Result<()> {
        no()
    }
    fn LocationName(&self) -> Result<BSTR> {
        no()
    }
    fn LocationURL(&self) -> Result<BSTR> {
        no()
    }
    fn Busy(&self) -> Result<VARIANT_BOOL> {
        no()
    }
}

impl IWebBrowserApp_Impl for Browser_Impl {
    fn HWND(&self) -> Result<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.window))
    }
    fn Visible(&self) -> Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }
    fn Name(&self) -> Result<BSTR> {
        Ok(BSTR::from("Tern"))
    }
    fn Quit(&self) -> Result<()> {
        no()
    }
    fn ClientToWindow(&self, _: *mut i32, _: *mut i32) -> Result<()> {
        no()
    }
    fn PutProperty(&self, _: &BSTR, _: &VARIANT) -> Result<()> {
        no()
    }
    fn GetProperty(&self, _: &BSTR) -> Result<VARIANT> {
        no()
    }
    fn FullName(&self) -> Result<BSTR> {
        no()
    }
    fn Path(&self) -> Result<BSTR> {
        no()
    }
    fn SetVisible(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn StatusBar(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetStatusBar(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn StatusText(&self) -> Result<BSTR> {
        no()
    }
    fn SetStatusText(&self, _: &BSTR) -> Result<()> {
        no()
    }
    fn ToolBar(&self) -> Result<i32> {
        no()
    }
    fn SetToolBar(&self, _: i32) -> Result<()> {
        no()
    }
    fn MenuBar(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetMenuBar(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn FullScreen(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetFullScreen(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
}

impl IServiceProvider_Impl for Browser_Impl {
    fn QueryService(
        &self,
        service: *const GUID,
        wanted: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        // SAFETY: COM passes valid pointers; `out` is cleared before use.
        unsafe {
            eprintln!("QueryService {:?} {:?}", *service, *wanted);
            *out = std::ptr::null_mut();
            if *service != SID_SFOLDER_VIEW {
                return no();
            }
            let view: IShellView = View {
                window: self.window,
                shown: self.shown.clone(),
                ask: self.ask.clone(),
            }
            .into();
            view.query(wanted, out).ok()
        }
    }
}

impl IOleWindow_Impl for View_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        eprintln!("GetWindow");
        Ok(handle(self.window))
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        no()
    }
}

impl IShellView_Impl for View_Impl {
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> Result<()> {
        eprintln!("SelectItem {flags} {:?}", self.shown.child(item));
        if let Some(path) = self.shown.child(item) {
            (self.ask)(Wanted { path, flags });
        }
        Ok(())
    }
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        E_NOTIMPL
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        no()
    }
    fn UIActivate(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn Refresh(&self) -> Result<()> {
        Ok(())
    }
    fn CreateViewWindow(
        &self,
        _: Ref<IShellView>,
        _: *const FOLDERSETTINGS,
        _: Ref<IShellBrowser>,
        _: *const RECT,
    ) -> Result<HWND> {
        no()
    }
    fn DestroyViewWindow(&self) -> Result<()> {
        no()
    }
    fn GetCurrentInfo(&self) -> Result<FOLDERSETTINGS> {
        no()
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> Result<()> {
        no()
    }
    fn SaveViewState(&self) -> Result<()> {
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, out: *mut *mut c_void) -> Result<()> {
        // SAFETY: COM passes a valid place for the answer.
        unsafe { out.write(std::ptr::null_mut()) };
        no()
    }
}

/// Our window's entry in Windows' list of open folders, removed when dropped.
pub struct Entry {
    list: IShellWindows,
    cookie: i32,
    shown: Arc<Shown>,
}

impl Entry {
    /// Call on the window's own thread, with OLE already initialised there. The
    /// requests arrive through that thread's message loop.
    ///
    /// `folder` is what the window starts on. A program that has just opened us
    /// looks for it the moment the entry appears, so it is announced beforehand.
    pub fn new(
        window: isize,
        folder: Option<&Path>,
        ask: impl Fn(Wanted) + Send + Sync + 'static,
    ) -> Result<Self> {
        let shown = Arc::<Shown>::default();
        let browser: IWebBrowserApp = Browser {
            window,
            shown: shown.clone(),
            ask: Arc::new(ask),
        }
        .into();
        // SAFETY: a system class.
        let list: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)? };
        if let Some(folder) = folder {
            let location = Location::of(folder)?;
            // SAFETY: both variants live across the call. A failure only means
            // the entry is announced a moment later instead.
            let _ = unsafe {
                list.RegisterPending(
                    GetCurrentThreadId() as i32,
                    &location.value,
                    &VARIANT::default(),
                    SWC_BROWSER,
                )
            };
        }
        // SAFETY: the object is held by the list until revoked.
        let cookie = unsafe { list.Register(&browser, window as i32, SWC_BROWSER)? };
        let entry = Self {
            list,
            cookie,
            shown,
        };
        // Windows refuses to be told of a page that has no folder, such as Home.
        if folder.is_some() {
            entry.showing(folder)?;
        }
        Ok(entry)
    }

    /// Says which folder the window now shows, or `None` for other pages.
    pub fn showing(&self, folder: Option<&Path>) -> Result<()> {
        let location = match folder {
            Some(folder) => Location::of(folder)?,
            None => Location::nowhere(),
        };
        self.shown.set(location.take_id());
        // SAFETY: the variant lives across the call.
        unsafe { self.list.OnNavigate(self.cookie, &location.value) }
    }
}

/// A folder in the two forms Windows wants: an id list, and a copy of its bytes
/// in a variant.
struct Location {
    id: std::cell::Cell<*mut ITEMIDLIST>,
    value: VARIANT,
}

impl Location {
    fn nowhere() -> Self {
        Self {
            id: Default::default(),
            value: VARIANT::default(),
        }
    }

    fn of(folder: &Path) -> Result<Self> {
        let mut found = Self::nowhere();
        let name = wide(folder);
        let mut id = std::ptr::null_mut();
        // SAFETY: the name is null terminated; `Drop` or `take_id` owns the id
        // list, and the variant copies the number of bytes it says it has.
        unsafe {
            SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut id, 0, None)?;
            found.id.set(id);
            found.value = InitVariantFromBuffer(id.cast(), ILGetSize(Some(id)))?;
        }
        Ok(found)
    }

    /// Hands the id list to the caller, who then frees it.
    fn take_id(&self) -> *mut ITEMIDLIST {
        self.id.replace(std::ptr::null_mut())
    }
}

impl Drop for Location {
    fn drop(&mut self) {
        // SAFETY: the id list is null or ours, and the variant is initialised.
        unsafe {
            ILFree(Some(self.id.get()));
            let _ = VariantClear(&mut self.value);
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        // Windows also drops the entry itself if the process dies.
        // SAFETY: the cookie this entry was given.
        let _ = unsafe { self.list.Revoke(self.cookie) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use windows::Win32::System::Ole::OleInitialize;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE,
        WINDOW_STYLE,
    };
    use windows::core::w;

    use super::*;

    /// Asks Windows to show two files, as a browser would, and expects the
    /// request to arrive here rather than opening a window.
    #[test]
    fn show_in_folder_reaches_us() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..\\..\\target")
            .join(format!("reveal-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let folder = std::path::absolute(folder).unwrap();
        let files = [folder.join("one.txt"), folder.join("two words.txt")];
        for file in &files {
            std::fs::write(file, "x").unwrap();
        }

        let (tx, rx) = channel();
        // SAFETY: OLE and the window stay on this thread, which pumps messages.
        let window = unsafe {
            OleInitialize(None).unwrap();
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Tern reveal test"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let entry = Entry::new(window.0 as isize, Some(&folder), move |wanted| {
            let _ = tx.send(wanted);
        })
        .unwrap();

        let mut caller = std::process::Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src\\reveal_caller.ps1"))
            .env("TERN_FOLDER", &folder)
            .env(
                "TERN_FILES",
                format!("{}|{}", files[0].display(), files[1].display()),
            )
            .spawn()
            .unwrap();
        let start = Instant::now();
        let mut got = Vec::new();
        while (got.len() < 2 || caller.try_wait().unwrap().is_none())
            && start.elapsed() < Duration::from_secs(30)
        {
            let mut message = MSG::default();
            // SAFETY: delivers this thread's messages, COM calls among them.
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            got.extend(rx.try_iter());
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(entry);
        // SAFETY: the window made above.
        unsafe { DestroyWindow(window).unwrap() };
        std::fs::remove_dir_all(&folder).unwrap();

        assert!(caller.wait().unwrap().success());
        let paths: Vec<_> = got.iter().map(|w| w.path.clone()).collect();
        assert_eq!(paths, files, "{got:?}");
        assert!(got.iter().all(|w| w.flags & SELECT != 0), "{got:?}");
    }
}
