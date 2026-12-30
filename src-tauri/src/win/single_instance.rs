//! Keeps a second copy of Tiro from starting, since only one process may record and own the Meeting store. Stands
//! in for `single_instance.rs`.

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};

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

/// Tells the user Tiro is already running and waits for OK.
pub fn report_already_running() {
    // SAFETY: both strings are NUL-terminated literals.
    unsafe {
        MessageBoxW(None, w!("Tiro is already running."), w!("Tiro"), MB_OK | MB_ICONINFORMATION);
    }
}
