//! Live previews inside the window: documents through the same preview handlers
//! Explorer uses, video and audio through Media Foundation.
//!
//! It runs on its own thread with its own child window, so a slow Office
//! previewer can't stall the file list.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, MFP_MEDIAPLAYER_STATE_PLAYING, MFP_OPTION_NONE, MFP_POSITIONTYPE_100NS,
    MFPCreateMediaPlayer,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToInt64};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance, IStream,
    STGM_READ, STGM_SHARE_DENY_NONE,
};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithFile, IInitializeWithStream};
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_DEFAULTTOSTAR, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW, IInitializeWithItem,
    IPreviewHandler, IShellItem, SHCreateItemFromParsingName, SHCreateStreamOnFileEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MoveWindow,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SW_HIDE,
    SW_SHOWNA, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS,
};
use windows::core::{Interface, PCWSTR, PWSTR, Result, w};

use crate::wide;

/// The registry id that marks a preview handler.
const HANDLER: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";

fn handler_id(path: &Path) -> Option<windows::core::GUID> {
    let extension = format!(".{}", path.extension()?.to_string_lossy());
    let (extension, handler) = (wide(Path::new(&extension)), wide(Path::new(HANDLER)));
    let mut out = [0u16; 64];
    let mut len = out.len() as u32;
    // SAFETY: inputs are null terminated and the output's length is passed.
    unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_DEFAULTTOSTAR,
            ASSOCSTR_SHELLEXTENSION,
            PCWSTR(extension.as_ptr()),
            PCWSTR(handler.as_ptr()),
            Some(PWSTR(out.as_mut_ptr())),
            &mut len,
        )
        .ok()
        .ok()?;
        CLSIDFromString(PCWSTR(out.as_ptr())).ok()
    }
}

/// Whether Windows has a previewer for this file.
pub fn can_preview(path: &Path) -> bool {
    handler_id(path).is_some()
}

enum Command {
    /// Show a document preview in this rectangle of the main window.
    Document(PathBuf, [i32; 4]),
    /// Play media; video is drawn in the rectangle.
    Media(PathBuf, [i32; 4]),
    Place([i32; 4]),
    Toggle,
    Seek(f32),
    Mute(bool),
    Hide,
}

/// What the window needs to know to draw the controls.
#[derive(Debug, Default, Clone, Copy)]
pub struct Playback {
    pub playing: bool,
    /// Seconds; zero until known.
    pub position: f32,
    pub length: f32,
}

#[derive(Default)]
pub struct Status {
    pub playback: Playback,
    /// The file that could not be previewed.
    pub failed: Option<PathBuf>,
}

pub struct Previewer {
    send: Sender<Command>,
    thread: u32,
    pub status: Arc<Mutex<Status>>,
}

impl Previewer {
    /// `parent` is the main window; `wake` asks it to redraw.
    pub fn new(parent: isize, wake: impl Fn() + Send + 'static) -> Option<Self> {
        let (send, commands) = channel();
        let (ready, started) = channel();
        let status: Arc<Mutex<Status>> = Arc::default();
        let shared = status.clone();
        std::thread::spawn(move || serve(parent, &commands, &ready, &shared, &wake));
        Some(Self {
            thread: started.recv().ok()?,
            send,
            status,
        })
    }

    fn post(&self, command: Command) {
        if self.send.send(command).is_ok() {
            // SAFETY: wakes the preview thread; no pointers are passed.
            let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
        }
    }

    pub fn document(&self, path: &Path, rect: [i32; 4]) {
        self.post(Command::Document(path.into(), rect));
    }

    pub fn media(&self, path: &Path, rect: [i32; 4]) {
        self.post(Command::Media(path.into(), rect));
    }

    pub fn place(&self, rect: [i32; 4]) {
        self.post(Command::Place(rect));
    }

    pub fn toggle(&self) {
        self.post(Command::Toggle);
    }

    /// `to` runs from 0 to 1.
    pub fn seek(&self, to: f32) {
        self.post(Command::Seek(to));
    }

    pub fn mute(&self, muted: bool) {
        self.post(Command::Mute(muted));
    }

    pub fn hide(&self) {
        self.post(Command::Hide);
    }
}

struct Host {
    window: HWND,
    handler: Option<IPreviewHandler>,
    player: Option<IMFPMediaPlayer>,
    rect: [i32; 4],
}

impl Host {
    fn close(&mut self) {
        // SAFETY: each object is shut down once and then released.
        unsafe {
            if let Some(handler) = self.handler.take() {
                let _ = handler.Unload();
            }
            if let Some(player) = self.player.take() {
                let _ = player.Shutdown();
            }
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }

    fn inner(&self) -> RECT {
        RECT {
            left: 0,
            top: 0,
            right: self.rect[2],
            bottom: self.rect[3],
        }
    }

    fn place(&mut self, rect: [i32; 4]) {
        self.rect = rect;
        let [x, y, width, height] = rect;
        // SAFETY: our own window, and objects that are still loaded.
        unsafe {
            let _ = MoveWindow(self.window, x, y, width, height, true);
            if let Some(handler) = &self.handler {
                let _ = handler.SetRect(&self.inner());
            }
            if let Some(player) = &self.player {
                let _ = player.UpdateVideo();
            }
        }
    }

    fn document(&mut self, path: &Path) -> Result<()> {
        let id = handler_id(path).ok_or_else(windows::core::Error::empty)?;
        let file = wide(path);
        // SAFETY: COM is initialised on this thread; every string and rectangle
        // outlives the call it is passed to.
        unsafe {
            // Most handlers live in their own process; a few only load here.
            let handler: IPreviewHandler = CoCreateInstance(&id, None, CLSCTX_LOCAL_SERVER)
                .or_else(|_| CoCreateInstance(&id, None, CLSCTX_INPROC_SERVER))?;
            let read = (STGM_READ | STGM_SHARE_DENY_NONE).0;
            if let Ok(init) = handler.cast::<IInitializeWithStream>() {
                let stream: IStream =
                    SHCreateStreamOnFileEx(PCWSTR(file.as_ptr()), read, 0, false, None)?;
                init.Initialize(&stream, STGM_READ.0)?;
            } else if let Ok(init) = handler.cast::<IInitializeWithFile>() {
                init.Initialize(PCWSTR(file.as_ptr()), STGM_READ.0)?;
            } else {
                let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(file.as_ptr()), None)?;
                handler
                    .cast::<IInitializeWithItem>()?
                    .Initialize(&item, STGM_READ.0)?;
            }
            let _ = ShowWindow(self.window, SW_SHOWNA);
            handler.SetWindow(self.window, &self.inner())?;
            handler.DoPreview()?;
            // Some ignore the rectangle given with the window.
            let _ = handler.SetRect(&self.inner());
            self.handler = Some(handler);
        }
        Ok(())
    }

    fn media(&mut self, path: &Path) -> Result<()> {
        let file = wide(path);
        let mut player = None;
        // SAFETY: the path is null terminated and the window is ours.
        unsafe {
            MFPCreateMediaPlayer(
                PCWSTR(file.as_ptr()),
                true,
                MFP_OPTION_NONE,
                None,
                Some(self.window),
                Some(&mut player),
            )?;
            let _ = ShowWindow(self.window, SW_SHOWNA);
        }
        self.player = player;
        Ok(())
    }

    fn playback(&self) -> Playback {
        let Some(player) = &self.player else {
            return Playback::default();
        };
        let seconds = |value: Result<PROPVARIANT>| {
            // SAFETY: the value came from the player and is only read.
            value
                .and_then(|v| unsafe { PropVariantToInt64(&v) })
                .map_or(0.0, |t| t as f32 / 1e7)
        };
        // SAFETY: a live player queried on its own thread.
        unsafe {
            Playback {
                playing: player
                    .GetState()
                    .is_ok_and(|s| s == MFP_MEDIAPLAYER_STATE_PLAYING),
                position: seconds(player.GetPosition(&MFP_POSITIONTYPE_100NS)),
                length: seconds(player.GetDuration(&MFP_POSITIONTYPE_100NS)),
            }
        }
    }

    fn run(&mut self, command: Command, status: &Mutex<Status>) {
        match command {
            Command::Document(path, rect) | Command::Media(path, rect)
                if rect[2] < 8 || rect[3] < 8 =>
            {
                let _ = path;
                self.close();
            }
            Command::Document(path, rect) => {
                self.close();
                self.place(rect);
                if self.document(&path).is_err() {
                    self.close();
                    if let Ok(mut status) = status.lock() {
                        status.failed = Some(path);
                    }
                }
            }
            Command::Media(path, rect) => {
                self.close();
                self.place(rect);
                if self.media(&path).is_err() {
                    self.close();
                    if let Ok(mut status) = status.lock() {
                        status.failed = Some(path);
                    }
                }
            }
            Command::Place(rect) => self.place(rect),
            // SAFETY: a live player on its own thread.
            Command::Toggle => unsafe {
                if let Some(player) = &self.player {
                    let _ = if self.playback().playing {
                        player.Pause()
                    } else {
                        player.Play()
                    };
                }
            },
            Command::Seek(to) => {
                let length = self.playback().length;
                if let Some(player) = &self.player {
                    let at = PROPVARIANT::from((length * to.clamp(0.0, 1.0) * 1e7) as i64);
                    // SAFETY: the value lives across the call.
                    let _ = unsafe { player.SetPosition(&MFP_POSITIONTYPE_100NS, &at) };
                }
            }
            Command::Mute(muted) => {
                if let Some(player) = &self.player {
                    // SAFETY: a live player on its own thread.
                    let _ = unsafe { player.SetMute(muted) };
                }
            }
            Command::Hide => self.close(),
        }
    }
}

fn serve(
    parent: isize,
    commands: &Receiver<Command>,
    ready: &Sender<u32>,
    status: &Mutex<Status>,
    wake: &impl Fn(),
) {
    let mut message = MSG::default();
    // SAFETY: creates this thread's message queue before anything is posted.
    let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) };
    // Reported before the window is made: creating a child sends messages to the
    // parent's thread, which would deadlock if it were still waiting on us.
    // SAFETY: no arguments.
    if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    // SAFETY: OLE stays initialised for the life of this thread; the class is a
    // built-in one and the parent is the live main window.
    let window = unsafe {
        OleInitialize(None).and_then(|()| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(HWND(parent as *mut _)),
                None,
                None,
                None,
            )
        })
    };
    let Ok(window) = window else { return };
    let mut host = Host {
        window,
        handler: None,
        player: None,
        rect: [0; 4],
    };
    let mut last = Playback::default();
    loop {
        // SAFETY: a standard message pump for the thread that owns the window.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: the message came from PeekMessageW.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        loop {
            match commands.try_recv() {
                Ok(command) => host.run(command, status),
                Err(TryRecvError::Empty) => break,
                // The window has gone.
                Err(TryRecvError::Disconnected) => return host.close(),
            }
        }
        let now = host.playback();
        let moved = now.playing != last.playing
            || (now.position - last.position).abs() > 0.2
            || now.length != last.length;
        if moved {
            last = now;
            if let Ok(mut status) = status.lock() {
                status.playback = now;
            }
            wake();
        }
        // Returns as soon as any message arrives, so the main window is never
        // kept waiting on this thread.
        // SAFETY: waits on this thread's own queue only.
        unsafe { MsgWaitForMultipleObjectsEx(None, 40, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_handlers_windows_has() {
        assert!(!can_preview(Path::new("C:\\x.no-such-type")));
        assert!(!can_preview(Path::new("C:\\no-extension")));
    }
}
