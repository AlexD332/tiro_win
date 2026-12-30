//! Screenshot capture on Windows: `PrintWindow`, which draws a window's own content even where others cover it.
//! Stands in for `grabber.rs`. Tested by hand.

use tiro_core::detection::Window;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsHungAppWindow, IsIconic, IsWindow};

use crate::screenshots::{CaptureError, Captured};
use crate::win::window_list;

/// Includes content drawn by the GPU, as browsers and Teams draw theirs (`PW_RENDERFULLCONTENT`).
const FULL_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

pub struct Grabber;

impl Grabber {
    pub fn new() -> Result<Self, String> {
        Ok(Self)
    }

    pub fn windows(&mut self) -> Option<Vec<Window>> {
        window_list::list().map_err(|e| tracing::warn!("could not list windows for screenshots: {e}")).ok()
    }

    pub fn capture(&mut self, id: &str) -> Result<Captured, CaptureError> {
        let window = window_list::handle(id).ok_or_else(|| CaptureError::Failed("not a window id".into()))?;
        // SAFETY: these only ask about the handle, and are safe to call with one that has gone.
        unsafe {
            if !IsWindow(Some(window)).as_bool() {
                return Err(CaptureError::Failed("the window has closed".into()));
            }
            // Nothing is drawn while minimized; asking a hung window would hang this thread with it.
            if IsIconic(window).as_bool() || IsHungAppWindow(window).as_bool() {
                return Err(CaptureError::Hidden);
            }
        }
        print(window).map_err(|e| CaptureError::Failed(e.message()))
    }
}

fn print(window: HWND) -> windows::core::Result<Captured> {
    let mut outer = RECT::default();
    let mut visible = RECT::default();
    // SAFETY: both rectangles are locals of the size passed.
    unsafe {
        GetWindowRect(window, &mut outer)?;
        // Without the invisible resize borders; the whole window if DWM won't say.
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut visible).cast(), size_of::<RECT>() as u32).is_err() {
            visible = outer;
        }
    }
    let (width, height) = ((outer.right - outer.left).max(0), (outer.bottom - outer.top).max(0));
    let pixels = draw(window, width, height)?;

    // Crop to what is visible of the window.
    let left = (visible.left - outer.left).clamp(0, width) as usize;
    let top = (visible.top - outer.top).clamp(0, height) as usize;
    let cropped_width = ((visible.right - outer.left).clamp(0, width) as usize).saturating_sub(left);
    let cropped_height = ((visible.bottom - outer.top).clamp(0, height) as usize).saturating_sub(top);
    let mut data = Vec::with_capacity(cropped_width * cropped_height * 4);
    for row in top..top + cropped_height {
        let start = (row * width as usize + left) * 4;
        data.extend_from_slice(&pixels[start..start + cropped_width * 4]);
    }
    // GDI leaves alpha unset; the window is opaque.
    for pixel in data.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Ok(Captured { data, width: cropped_width, height: cropped_height, stride: cropped_width * 4 })
}

/// The window drawn into a top-down BGRA bitmap of `width`×`height`.
fn draw(window: HWND, width: i32, height: i32) -> windows::core::Result<Vec<u8>> {
    let failed = || windows::core::Error::from_thread();
    if width == 0 || height == 0 {
        return Err(failed());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the bitmap's bits are read only while it is alive, within its `width`×`height`×4 bytes, and both
    // GDI objects are released on every path.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(failed());
        }
        let mut bits = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) => bitmap,
            Err(e) => {
                let _ = DeleteDC(dc);
                return Err(e);
            }
        };
        let previous = SelectObject(dc, bitmap.into());
        let pixels = if PrintWindow(window, dc, FULL_CONTENT).as_bool() {
            let _ = GdiFlush();
            Ok(std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4).to_vec())
        } else {
            Err(failed())
        };
        SelectObject(dc, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        pixels
    }
}
