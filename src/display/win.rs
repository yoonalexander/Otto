//! Win32 monitor enumeration using `EnumDisplayMonitors`, `GetMonitorInfoW`, and
//! `GetDpiForMonitor`.
//!
//! All `unsafe` code for display enumeration lives in this module with `// SAFETY:` comments.

use std::mem::size_of;

use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;

use super::model::{
    DEFAULT_DPI, DisplayError, DisplayProvider, MonitorId, MonitorInfo, MonitorRect, sort_monitors,
};

/// Live Win32 implementation of [`DisplayProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct WinDisplayProvider;

impl WinDisplayProvider {
    pub const fn new() -> Self {
        Self
    }
}

struct EnumState {
    monitors: Vec<MonitorInfo>,
}

fn rect_to_monitor_rect(r: RECT) -> MonitorRect {
    let width = (i64::from(r.right) - i64::from(r.left)).clamp(0, i64::from(i32::MAX)) as i32;
    let height = (i64::from(r.bottom) - i64::from(r.top)).clamp(0, i64::from(i32::MAX)) as i32;
    MonitorRect {
        left: r.left,
        top: r.top,
        width,
        height,
    }
}

fn decode_device_name(buf: &[u16; 32]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Callback invoked synchronously by `EnumDisplayMonitors`. Contains no panicking paths.
unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    if data.0 == 0 {
        return BOOL(0);
    }

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let info_ptr: *mut MONITORINFO = (&mut info as *mut MONITORINFOEXW).cast();

    // SAFETY: `info` is a valid, properly aligned `MONITORINFOEXW` whose `monitorInfo.cbSize`
    // is set to `size_of::<MONITORINFOEXW>()`. Casting its address to `*mut MONITORINFO` is
    // the documented Win32 convention for `GetMonitorInfoW`.
    let ok = unsafe { GetMonitorInfoW(hmonitor, info_ptr) }.as_bool();
    if !ok {
        return BOOL(1);
    }

    let mut dpi_x = DEFAULT_DPI;
    let mut dpi_y = DEFAULT_DPI;
    // SAFETY: `hmonitor` was provided by `EnumDisplayMonitors` and `dpi_x`/`dpi_y` are valid
    // writable `u32` stack variables. If the query fails we keep `DEFAULT_DPI`.
    if unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err()
        || dpi_x == 0
        || dpi_y == 0
    {
        dpi_x = DEFAULT_DPI;
        dpi_y = DEFAULT_DPI;
    }

    let state_ptr = data.0 as *mut EnumState;
    // SAFETY: `data.0` was created from `&mut EnumState` in `WinDisplayProvider::monitors`,
    // which outlives the synchronous `EnumDisplayMonitors` call on this thread.
    let state = unsafe { &mut *state_ptr };
    state.monitors.push(MonitorInfo {
        id: MonitorId(decode_device_name(&info.szDevice)),
        bounds: rect_to_monitor_rect(info.monitorInfo.rcMonitor),
        work_area: rect_to_monitor_rect(info.monitorInfo.rcWork),
        is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
        dpi_x,
        dpi_y,
    });

    BOOL(1)
}

impl DisplayProvider for WinDisplayProvider {
    fn monitors(&self) -> Result<Vec<MonitorInfo>, DisplayError> {
        let mut state = EnumState {
            monitors: Vec::new(),
        };
        let lparam = LPARAM((&mut state as *mut EnumState) as isize);

        // SAFETY: `EnumDisplayMonitors` invokes `enum_monitor_proc` synchronously on the
        // calling thread; `state` remains alive and exclusively borrowed for the entire call.
        let ok =
            unsafe { EnumDisplayMonitors(None, None, Some(enum_monitor_proc), lparam) }.as_bool();
        if !ok {
            return Err(DisplayError::EnumerationFailed {
                detail: "EnumDisplayMonitors returned FALSE".to_string(),
            });
        }
        if state.monitors.is_empty() {
            return Err(DisplayError::NoMonitorsFound);
        }
        sort_monitors(&mut state.monitors);
        Ok(state.monitors)
    }
}
