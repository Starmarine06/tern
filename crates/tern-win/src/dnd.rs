//! Drag and drop both ways, using the same protocol as Explorer.
//!
//! The window tells us where its folders are each frame (`Board::zones`); drops
//! and hover highlighting are worked out from that.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{
    MK_CONTROL, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
};
use windows::Win32::UI::Shell::{
    BHID_DataObject, DefSubclassProc, HDROP, IShellItemArray, SHCreateShellItemArrayFromIDLists,
    SHDoDragDrop, SHParseDisplayName, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, PostMessageW, WM_APP, WM_LBUTTONUP, WM_MOUSEMOVE,
};
use windows::core::{PCWSTR, Ref, Result, implement};

use crate::{clipboard, wide};

const START_DRAG: u32 = WM_APP + 7;

/// A folder shown somewhere in the window, in client pixels.
#[derive(Debug, Clone)]
pub struct Zone {
    pub rect: [f32; 4],
    pub folder: PathBuf,
}

#[derive(Debug)]
pub struct Dropped {
    pub items: Vec<PathBuf>,
    pub into: PathBuf,
    pub copy: bool,
    /// Dragged with the right button, so ask what to do.
    pub ask: bool,
}

/// Shared between the window and the drop target.
#[derive(Default)]
pub struct Board {
    /// Later zones sit on top of earlier ones.
    pub zones: Vec<Zone>,
    /// The zone under a drag, for highlighting.
    pub hover: Option<Zone>,
    pub dropped: Vec<Dropped>,
}

pub type Shared = Arc<Mutex<Board>>;

fn zone_at(zones: &[Zone], x: f32, y: f32) -> Option<&Zone> {
    zones.iter().rev().find(|z| {
        let [left, top, right, bottom] = z.rect;
        x >= left && x < right && y >= top && y < bottom
    })
}

/// Whether dropping `items` on `into` copies (`true`) or moves them, as Explorer
/// decides it. `None` if the drop makes no sense.
pub fn choose(items: &[PathBuf], into: &Path, ctrl: bool, shift: bool) -> Option<bool> {
    let first = items.first()?;
    // A folder can't go inside itself.
    if items.iter().any(|i| into.starts_with(i)) {
        return None;
    }
    let same_drive = first.components().next() == into.components().next();
    let copy = ctrl || (!shift && !same_drive);
    // Moving something to where it already is does nothing.
    if !copy && items.iter().all(|i| i.parent() == Some(into)) {
        return None;
    }
    Some(copy)
}

fn files_in(data: &IDataObject) -> Vec<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: the medium is released after its handle has been read.
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let files = clipboard::files_in(HDROP(medium.u.hGlobal.0));
        ReleaseStgMedium(&mut medium);
        files
    }
}

#[implement(IDropTarget)]
struct Target {
    window: isize,
    board: Shared,
    dragged: Mutex<Vec<PathBuf>>,
    right: std::sync::atomic::AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Target_Impl {
    fn dragged(&self) -> Vec<PathBuf> {
        self.dragged.lock().map(|d| d.clone()).unwrap_or_default()
    }

    fn set_dragged(&self, items: Vec<PathBuf>) {
        if let Ok(mut dragged) = self.dragged.lock() {
            *dragged = items;
        }
    }

    /// Finds the folder under the pointer and what a drop there would do.
    fn aim(&self, keys: MODIFIERKEYS_FLAGS, point: &POINTL) -> Option<(Zone, bool)> {
        let mut at = POINT {
            x: point.x,
            y: point.y,
        };
        // SAFETY: converts a point for our own window.
        let _ = unsafe { ScreenToClient(HWND(self.window as *mut _), &mut at) };
        let zone = {
            let board = self.board.lock().ok()?;
            zone_at(&board.zones, at.x as f32, at.y as f32)?.clone()
        };
        let held = |key: MODIFIERKEYS_FLAGS| keys.0 & key.0 != 0;
        let copy = choose(
            &self.dragged(),
            &zone.folder,
            held(MK_CONTROL),
            held(MK_SHIFT),
        )?;
        Some((zone, copy))
    }

    fn hover(&self, keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) {
        // The button is no longer down by the time it is dropped, so note it now.
        self.right.store(
            keys.0 & MK_RBUTTON.0 != 0,
            std::sync::atomic::Ordering::Relaxed,
        );
        let aim = self.aim(keys, point);
        let answer = match &aim {
            Some((_, true)) => DROPEFFECT_COPY,
            Some((_, false)) => DROPEFFECT_MOVE,
            None => DROPEFFECT_NONE,
        };
        // SAFETY: Windows passes a valid pointer for the reply.
        if let Some(effect) = unsafe { effect.as_mut() } {
            *effect = answer;
        }
        if let Ok(mut board) = self.board.lock() {
            board.hover = aim.map(|a| a.0);
        }
        (self.wake)();
    }

    fn end(&self) {
        self.set_dragged(Vec::new());
        if let Ok(mut board) = self.board.lock() {
            board.hover = None;
        }
        (self.wake)();
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.set_dragged(data.as_ref().map(files_in).unwrap_or_default());
        self.hover(keys, point, effect);
        Ok(())
    }

    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.hover(keys, point, effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.end();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.set_dragged(data.as_ref().map(files_in).unwrap_or_default());
        let aim = self.aim(keys, point);
        // SAFETY: Windows passes a valid pointer for the reply.
        if let Some(effect) = unsafe { effect.as_mut() } {
            // We move the files ourselves, so the source must not delete them:
            // answering "copy" or "none" is what guarantees that.
            *effect = if aim.is_some() {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        if let (Some((zone, copy)), Ok(mut board)) = (aim, self.board.lock()) {
            board.dropped.push(Dropped {
                items: self.dragged(),
                into: zone.folder,
                copy,
                ask: self.right.load(std::sync::atomic::Ordering::Relaxed),
            });
        }
        self.end();
        Ok(())
    }
}

thread_local! {
    /// Items waiting for the drag to begin.
    static PENDING: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

fn data_object(items: &[PathBuf]) -> Result<IDataObject> {
    let mut ids = Vec::new();
    for path in items {
        let path = wide(path);
        let mut id = std::ptr::null_mut();
        // SAFETY: the path is null terminated; `id` receives an allocation we own.
        unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut id, 0, None)? };
        ids.push(id);
    }
    let list: Vec<_> = ids.iter().map(|id| id.cast_const()).collect();
    // SAFETY: every id is valid until freed just below; the array copies them.
    let array: Result<IShellItemArray> = unsafe { SHCreateShellItemArrayFromIDLists(&list) };
    for id in ids {
        // SAFETY: allocated by SHParseDisplayName and freed once.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(id.cast())) };
    }
    // SAFETY: a standard handler id on a valid array.
    unsafe { array?.BindToHandler(None, &BHID_DataObject) }
}

/// Runs the drag's own message loop until the button is released.
fn drag(window: HWND) {
    let items = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    let Ok(data) = data_object(&items) else {
        return;
    };
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    // SAFETY: a live window and data object; Windows supplies the drag image.
    let _ = unsafe { SHDoDragDrop(Some(window), &data, None, allowed) };
    // The drag loop swallows the button release, so the window would think the
    // button is still held.
    let mut at = POINT::default();
    // SAFETY: reads the pointer and posts messages to our own window.
    unsafe {
        let _ = GetCursorPos(&mut at);
        let _ = ScreenToClient(window, &mut at);
        let packed = |x: i32| LPARAM((x as u16 as isize) | ((at.y as u16 as isize) << 16));
        // The toolkit drops a release when it has lost track of the pointer, so
        // tell it where the pointer is first. Two positions, because a move to
        // where it last was is ignored.
        for x in [at.x + 1, at.x] {
            let _ = PostMessageW(Some(window), WM_MOUSEMOVE, WPARAM(0), packed(x));
        }
        let _ = PostMessageW(Some(window), WM_LBUTTONUP, WPARAM(0), packed(at.x));
    }
}

unsafe extern "system" fn subclass(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == START_DRAG {
        drag(window);
        return LRESULT(0);
    }
    // SAFETY: passes the message on exactly as received.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Makes `window` accept drops and able to start drags. Call on its own thread,
/// with the toolkit's built-in drag and drop turned off.
pub fn register(
    window: isize,
    board: Shared,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<()> {
    let handle = HWND(window as *mut _);
    let target: IDropTarget = Target {
        window,
        board,
        dragged: Mutex::default(),
        right: Default::default(),
        wake: Box::new(wake),
    }
    .into();
    // SAFETY: OLE stays initialised for the life of the UI thread, and the target
    // is held by Windows until the window is destroyed.
    unsafe {
        OleInitialize(None)?;
        RegisterDragDrop(handle, &target)?;
        SetWindowSubclass(handle, Some(subclass), 1, 0).ok()?;
    }
    Ok(())
}

/// Begins dragging `items` once the current frame has finished.
pub fn start(window: isize, items: Vec<PathBuf>) {
    if items.is_empty() || window == 0 {
        return;
    }
    PENDING.with(|p| *p.borrow_mut() = items);
    // SAFETY: posts a private message to our own window.
    let _ = unsafe {
        PostMessageW(
            Some(HWND(window as *mut _)),
            START_DRAG,
            WPARAM(0),
            LPARAM(0),
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn chooses_copy_or_move_like_explorer() {
        let items = paths(&["C:\\a\\file", "C:\\a\\folder"]);
        let to = Path::new;
        assert_eq!(choose(&items, to("C:\\b"), false, false), Some(false));
        assert_eq!(choose(&items, to("D:\\b"), false, false), Some(true));
        assert_eq!(choose(&items, to("C:\\b"), true, false), Some(true));
        assert_eq!(choose(&items, to("D:\\b"), false, true), Some(false));
        assert_eq!(choose(&items, to("C:\\a"), false, false), None);
        assert_eq!(choose(&items, to("C:\\a"), true, false), Some(true));
        assert_eq!(choose(&items, to("C:\\a\\folder\\in"), true, false), None);
    }

    #[test]
    fn the_top_zone_wins() {
        let zone = |rect, folder: &str| Zone {
            rect,
            folder: folder.into(),
        };
        let zones = [
            zone([0.0, 0.0, 100.0, 100.0], "list"),
            zone([0.0, 10.0, 100.0, 20.0], "row"),
        ];
        let at = |x, y| zone_at(&zones, x, y).map(|z| z.folder.clone());
        assert_eq!(at(5.0, 15.0), Some("row".into()));
        assert_eq!(at(5.0, 50.0), Some("list".into()));
        assert_eq!(at(500.0, 50.0), None);
    }

    /// The data we hand to other programs must contain the files.
    #[test]
    fn dragged_data_carries_the_file_paths() {
        let file = std::env::temp_dir().join(format!("tern-drag-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // SAFETY: COM is initialised and used on this scoped thread only.
                unsafe { OleInitialize(None).unwrap() };
                let data = data_object(std::slice::from_ref(&file)).unwrap();
                let found = files_in(&data);
                assert_eq!(found.len(), 1);
                assert_eq!(found[0].file_name(), file.file_name());
            });
        });
        std::fs::remove_file(file).unwrap();
    }
}
