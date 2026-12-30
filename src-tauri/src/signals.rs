//! Detection's view of the Linux desktop: PipeWire streams, KWin windows, and prompts as freedesktop
//! notifications. Windows has its own in `win/signals.rs`. Tested by hand.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::Connection;
use dbus::message::MatchRule;
use tauri::AppHandle;

use crate::detection::Input;
use crate::kwin::WindowLister;
use crate::streams;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const DBUS_TIMEOUT: Duration = Duration::from_secs(2);
/// `NotificationClosed` reason for a notification the user dismissed.
const DISMISSED_BY_USER: u32 = 2;

pub struct Signals {
    conn: Connection,
    windows: WindowLister,
}

impl Signals {
    pub fn new(_app: &AppHandle, inputs: Sender<Input>) -> Result<Self, String> {
        let conn = Connection::new_session().map_err(|e| format!("no D-Bus session: {e}"))?;

        let (stream_tx, stream_rx) = mpsc::channel();
        streams::watch(stream_tx);
        forward(stream_rx, inputs.clone(), Input::Detector);

        let (windows_tx, windows_rx) = mpsc::channel();
        let windows = WindowLister::new(&conn, "windows", windows_tx).map_err(|e| format!("could not write the KWin script: {e}"))?;
        forward(windows_rx, inputs.clone(), Input::Windows);

        let actions = inputs.clone();
        conn.add_match(MatchRule::new_signal(NOTIFICATIONS, "ActionInvoked"), move |(id, action): (u32, String), _, _| {
            let _ = actions.send(Input::Answer { id, action });
            true
        })
        .map_err(|e| e.to_string())?;
        let closed = inputs;
        conn.add_match(MatchRule::new_signal(NOTIFICATIONS, "NotificationClosed"), move |(id, reason): (u32, u32), _, _| {
            if reason == DISMISSED_BY_USER {
                let _ = closed.send(Input::Dismissed { id });
            }
            true
        })
        .map_err(|e| e.to_string())?;
        Ok(Self { conn, windows })
    }

    /// Handles what has arrived over D-Bus, waiting up to `wait` for something.
    pub fn pump(&mut self, wait: Duration) -> Result<(), String> {
        self.conn.process(wait).map(drop).map_err(|e| format!("D-Bus connection lost: {e}"))
    }

    /// Asks for the window list; it arrives as `Input::Windows`.
    pub fn request_windows(&mut self) -> Result<(), String> {
        self.windows.request(&self.conn).map_err(|e| e.to_string())
    }

    /// Shows a prompt that stays until answered or closed; `actions` are (id, label) pairs.
    pub fn notify(&mut self, title: &str, body: &str, actions: &[(&str, &str)]) -> Result<u32, String> {
        let mut hints = PropMap::new();
        hints.insert("urgency".into(), Variant(Box::new(1u8) as Box<dyn RefArg>));
        let actions: Vec<&str> = actions.iter().flat_map(|&(id, label)| [id, label]).collect();
        let proxy = self.conn.with_proxy(NOTIFICATIONS, NOTIFICATIONS_PATH, DBUS_TIMEOUT);
        // Timeout 0: the prompt stays until answered or taken down.
        let (id,): (u32,) = proxy
            .method_call(NOTIFICATIONS, "Notify", ("Tiro", 0u32, "media-record", title, body, actions, hints, 0i32))
            .map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn close(&mut self, id: u32) {
        let proxy = self.conn.with_proxy(NOTIFICATIONS, NOTIFICATIONS_PATH, DBUS_TIMEOUT);
        let _: Result<(), _> = proxy.method_call(NOTIFICATIONS, "CloseNotification", (id,));
    }
}

/// Passes everything from `rx` on to `tx` as an Input, on a thread of its own.
fn forward<T: Send + 'static>(rx: Receiver<T>, tx: Sender<Input>, wrap: fn(T) -> Input) {
    std::thread::spawn(move || {
        for item in rx {
            if tx.send(wrap(item)).is_err() {
                break;
            }
        }
    });
}
