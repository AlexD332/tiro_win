//! Screenshot capture on Linux: windows are listed and captured through KWin (`ScreenShot2`). Windows has its own
//! in `win/grabber.rs`. Tested by hand.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use dbus::arg::{prop_cast, PropMap, RefArg, Variant};
use dbus::blocking::Connection;
use tiro_core::detection::Window;
use tiro_core::screenshots::into_bgra;

use crate::kwin::WindowLister;
use crate::screenshots::{CaptureError, Captured};

const NOT_AUTHORIZED_ERROR: &str = "org.kde.KWin.ScreenShot2.Error.NoAuthorized";
/// How long a capture, or a window list, may take before that poll is given up.
const TIMEOUT: Duration = Duration::from_secs(5);
const WINDOW_LIST_WAIT: Duration = Duration::from_secs(2);

pub struct Grabber {
    conn: Connection,
    lister: WindowLister,
    windows: mpsc::Receiver<Vec<Window>>,
}

impl Grabber {
    pub fn new() -> Result<Self, String> {
        let conn = Connection::new_session().map_err(|e| format!("no D-Bus session: {e}"))?;
        let (windows_tx, windows) = mpsc::channel();
        let lister = WindowLister::new(&conn, "screenshots", windows_tx).map_err(|e| format!("could not write the KWin script: {e}"))?;
        Ok(Self { conn, lister, windows })
    }

    /// The open windows, bottom of the stacking order first; `None` if KWin doesn't say.
    pub fn windows(&mut self) -> Option<Vec<Window>> {
        list_windows(&self.conn, &self.lister, &self.windows)
    }

    pub fn capture(&mut self, id: &str) -> Result<Captured, CaptureError> {
        capture_window(&self.conn, id)
    }
}

impl From<io::Error> for CaptureError {
    fn from(e: io::Error) -> Self {
        CaptureError::Failed(e.to_string())
    }
}

/// Asks KWin for the window list and waits for it; `None` if it doesn't come.
fn list_windows(conn: &Connection, lister: &WindowLister, rx: &mpsc::Receiver<Vec<Window>>) -> Option<Vec<Window>> {
    if let Err(e) = lister.request(conn) {
        tracing::warn!("could not list windows for screenshots: {e}");
        return None;
    }
    let deadline = Instant::now() + WINDOW_LIST_WAIT;
    while Instant::now() < deadline {
        conn.process(Duration::from_millis(50)).ok()?;
        if let Some(windows) = rx.try_iter().last() {
            return Some(windows);
        }
    }
    None
}

/// One ScreenShot2 capture of the window with KWin id `id`. KWin answers with the frame's size and format,
/// and writes the pixels to a pipe, which is read on a thread of its own until KWin closes it.
fn capture_window(conn: &Connection, id: &str) -> Result<Captured, CaptureError> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let read_end = unsafe { File::from_raw_fd(fds[0]) };
    let write_end = unsafe { dbus::arg::OwnedFd::new(fds[1]) };
    let reader = std::thread::spawn(move || read_to_close(read_end));

    let mut options = PropMap::new();
    for (key, on) in [("include-cursor", false), ("include-decoration", false), ("native-resolution", true)] {
        options.insert(key.into(), Variant(Box::new(on) as Box<dyn RefArg>));
    }
    let proxy = conn.with_proxy("org.kde.KWin", "/org/kde/KWin/ScreenShot2", TIMEOUT);
    // The call takes our end of the pipe with it, so the reader sees the pipe close once KWin closes its copy.
    let reply: Result<(PropMap,), dbus::Error> =
        proxy.method_call("org.kde.KWin.ScreenShot2", "CaptureWindow", (id, options, write_end));
    let data = reader.join().map_err(|_| CaptureError::Failed("the pipe reader panicked".into()))?;
    let (meta,) = reply.map_err(|e| match e.name() {
        Some(NOT_AUTHORIZED_ERROR) => CaptureError::NotAuthorized,
        _ => CaptureError::Failed(e.to_string()),
    })?;
    let mut data = data?;

    let field = |key: &str| prop_cast::<u32>(&meta, key).map(|v| *v as usize);
    let (Some(width), Some(height), Some(stride), Some(format)) = (field("width"), field("height"), field("stride"), field("format"))
    else {
        return Err(CaptureError::Failed("KWin's reply lacks the frame size".into()));
    };
    if width == 0 || height == 0 || stride < width * 4 || data.len() < stride * (height - 1) + width * 4 {
        return Err(CaptureError::Failed(format!("short frame: {} bytes for {width}×{height}", data.len())));
    }
    if !into_bgra(format as u32, &mut data, width, height, stride) {
        return Err(CaptureError::Failed(format!("unsupported image format {format}")));
    }
    Ok(Captured { data, width, height, stride })
}

/// Reads until the writer closes the pipe; gives up after `TIMEOUT`, so a failed call can't hang the reader.
fn read_to_close(mut file: File) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    let mut data = Vec::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "KWin did not finish sending the frame"));
        }
        let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        match unsafe { libc::poll(&mut poll, 1, left.as_millis().max(1) as i32) } {
            0 => continue,
            n if n < 0 => {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
            _ => match file.read(&mut buffer)? {
                0 => return Ok(data),
                n => data.extend_from_slice(&buffer[..n]),
            },
        }
    }
}
