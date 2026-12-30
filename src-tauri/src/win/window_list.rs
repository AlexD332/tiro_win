//! The open top-level windows, bottom of the stacking order first, as KWin lists them on Linux. A window's class is
//! its program's executable name. Tested by hand.

use std::collections::HashMap;

use tiro_core::detection::Window;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, TRUE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

use crate::win::processes::processes;

struct Listing {
    processes: HashMap<u32, (u32, String)>,
    windows: Vec<Window>,
}

pub fn list() -> windows::core::Result<Vec<Window>> {
    let mut listing = Listing { processes: processes(), windows: Vec::new() };
    // SAFETY: the callback runs only during this call, and `listing` outlives it.
    unsafe { EnumWindows(Some(add), LPARAM(&raw mut listing as isize))? };
    listing.windows.reverse();
    Ok(listing.windows)
}

/// A window's id as the screenshot capture takes it back.
pub fn handle(id: &str) -> Option<HWND> {
    id.parse::<isize>().ok().map(|raw| HWND(raw as *mut _))
}

unsafe extern "system" fn add(window: HWND, listing: LPARAM) -> BOOL {
    // SAFETY: `list` passes a pointer to its `Listing`, and nothing else touches it while EnumWindows runs.
    let listing = unsafe { &mut *(listing.0 as *mut Listing) };
    let mut title = [0u16; 512];
    let mut cloaked = 0u32;
    let mut pid = 0u32;
    // SAFETY: every out-parameter is a local of the size passed.
    let length = unsafe {
        if !IsWindowVisible(window).as_bool() {
            return TRUE;
        }
        // Cloaked windows are on other virtual desktops or are suspended apps' placeholders.
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        GetWindowThreadProcessId(window, Some(&mut pid));
        // Skipped before asking for a title: asking one of our own windows waits on the UI thread.
        if cloaked != 0 || pid == std::process::id() {
            return TRUE;
        }
        GetWindowTextW(window, &mut title)
    };
    if length > 0 {
        let class = listing.processes.get(&pid).map(|(_, name)| name.clone()).unwrap_or_default();
        let caption = String::from_utf16_lossy(&title[..length as usize]);
        listing.windows.push(Window { id: (window.0 as isize).to_string(), class, caption });
    }
    TRUE
}
