//! Hook-free Win32 screen pixel color sampler (`GetDC` / `GetPixel` / `ReleaseDC`).

use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};

use super::color::{RgbColor, ScreenColorProvider};

/// `CLR_INVALID` returned by Win32 `GetPixel` on failure or out-of-bounds coordinates.
const CLR_INVALID: u32 = 0xFFFF_FFFF;

/// Live Win32 [`ScreenColorProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct WinScreenColorProvider;

impl WinScreenColorProvider {
    pub const fn new() -> Self {
        Self
    }
}

impl ScreenColorProvider for WinScreenColorProvider {
    fn pixel_at(&self, x: i32, y: i32) -> Option<RgbColor> {
        // SAFETY: Passing `None` acquires the entire virtual screen DC; checked non-null below.
        let hdc = unsafe { GetDC(None) };
        if hdc.0.is_null() {
            return None;
        }
        // SAFETY: `hdc` is a valid screen DC acquired above.
        let raw = unsafe { GetPixel(hdc, x, y) }.0;
        // SAFETY: Releases the exact DC acquired above.
        let _ = unsafe { ReleaseDC(None, hdc) };
        if raw == CLR_INVALID {
            return None;
        }
        // Win32 COLORREF is `0x00BBGGRR`.
        Some(RgbColor::new(
            (raw & 0xFF) as u8,
            ((raw >> 8) & 0xFF) as u8,
            ((raw >> 16) & 0xFF) as u8,
        ))
    }
}
