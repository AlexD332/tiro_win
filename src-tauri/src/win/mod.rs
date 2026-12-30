//! What the Windows desktop's modules share. The modules themselves stand in for the Linux ones of the same name
//! (see `lib.rs`); they are tested by hand.

pub mod processes;
pub mod streams;
pub mod toast;
pub mod window_list;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// Joins the calling thread to COM, which WASAPI needs. Harmless on a thread that already has.
pub fn init_com() {
    // SAFETY: no reserved argument. An error means the thread already uses COM another way, which also serves.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

/// A NUL-terminated UTF-16 string for a Win32 call.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
