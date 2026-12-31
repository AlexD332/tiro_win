//! Keeps a second copy of Tiro from starting, since only one process may record and own the Meeting store. A second
//! launch asks the running copy to show its window instead. Stands in for `single_instance.rs`.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, MessageBoxW, ASFW_ANY, MB_ICONINFORMATION, MB_OK,
};

/// Set by a second launch to have the running Tiro show its window.
const SHOW: PCWSTR = w!(r"Local\app.tiro.show");

/// Keep it alive for the life of the process; Windows releases the mutex when the process ends, even by a crash.
pub struct Guard(Option<HANDLE>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            // SAFETY: the handle is ours and closed once.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// Takes the instance lock, or returns `None` if another Tiro of this user's session holds it.
pub fn acquire() -> Option<Guard> {
    // SAFETY: the name is a NUL-terminated literal; GetLastError is read straight after the call that sets it.
    unsafe {
        match CreateMutexW(None, false, w!(r"Local\app.tiro.instance")) {
            Ok(handle) => {
                let guard = Guard(Some(handle));
                (GetLastError() != ERROR_ALREADY_EXISTS).then_some(guard)
            }
            Err(e) => {
                // Better to run unguarded than not at all.
                tracing::warn!("could not take the instance lock: {e}");
                Some(Guard(None))
            }
        }
    }
}

/// Calls `show` each time a second launch asks for the window, for the life of the app.
pub fn on_show_request(show: impl Fn() + Send + 'static) {
    let spawned = std::thread::Builder::new().name("show-requests".into()).spawn(move || {
        // SAFETY: the name is a NUL-terminated literal, and the handle is used only by this thread.
        let event = match unsafe { CreateEventW(None, false, false, SHOW) } {
            Ok(event) => event,
            Err(e) => return tracing::warn!("opening Tiro again won't show its window: {e}"),
        };
        // SAFETY: the handle stays open while the loop runs.
        while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
            show();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("opening Tiro again won't show its window: {e}");
    }
}

/// Asks the running Tiro to show its window; `false` if it can't be reached.
pub fn show_running() -> bool {
    // SAFETY: the name is a NUL-terminated literal, and the handle is closed once.
    unsafe {
        // Only the process the user just started may bring a window to the front; hand that on.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, SHOW) else { return false };
        let set = SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        set
    }
}

/// Tells the user Tiro is already running and waits for OK.
pub fn report_already_running() {
    // SAFETY: both strings are NUL-terminated literals.
    unsafe {
        MessageBoxW(None, w!("Tiro is already running."), w!("Tiro"), MB_OK | MB_ICONINFORMATION);
    }
}
