//! Hook-free Win32 foreground window inspector.
//!
//! Queries only the currently focused window on demand via `GetForegroundWindow`,
//! `GetWindowTextW`, `GetWindowRect`, and optional `OpenProcess` /
//! `QueryFullProcessImageNameW` (with `PROCESS_QUERY_LIMITED_INFORMATION`).
//! Never installs global hooks and never attempts privilege elevation.

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows::core::{BOOL, PWSTR};

use super::focus::{ForegroundProvider, ForegroundWindowInfo, TargetWindowRule};
use super::model::MonitorRect;

/// Live Win32 [`ForegroundProvider`].
#[derive(Debug, Default, Clone, Copy)]
pub struct WinForegroundProvider;

impl WinForegroundProvider {
    pub const fn new() -> Self {
        Self
    }
}

struct EnumSearchCtx<'a> {
    rule: &'a TargetWindowRule,
    found: bool,
}

unsafe extern "system" fn enum_rule_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: Caller passes a valid pointer to stack-allocated `EnumSearchCtx` for the
    // synchronous duration of `EnumWindows`.
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumSearchCtx<'_>) };
    // SAFETY: `hwnd` is supplied by `EnumWindows`; read-only visibility query.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    let info = window_info_for_hwnd(hwnd);
    if ctx.rule.matches(&info) {
        ctx.found = true;
        return BOOL(0);
    }
    BOOL(1)
}

fn window_info_for_hwnd(hwnd: HWND) -> ForegroundWindowInfo {
    let mut title_buf = [0u16; 512];
    // SAFETY: `hwnd` is non-null and `title_buf` is a writable UTF-16 buffer of its exact length.
    let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    let title = if title_len > 0 {
        let len = (title_len as usize).min(title_buf.len());
        String::from_utf16_lossy(&title_buf[..len])
    } else {
        String::new()
    };

    let mut rc = RECT::default();
    // SAFETY: `hwnd` is non-null and `rc` is a valid writable `RECT`.
    let rect_ok = unsafe { GetWindowRect(hwnd, &mut rc) }.is_ok();
    let rect = if rect_ok {
        MonitorRect {
            left: rc.left,
            top: rc.top,
            width: rc.right.saturating_sub(rc.left),
            height: rc.bottom.saturating_sub(rc.top),
        }
    } else {
        MonitorRect {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        }
    };

    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` is a valid writable `u32`.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let process_name = if pid != 0 {
        query_process_basename(pid)
    } else {
        None
    };

    ForegroundWindowInfo {
        title,
        process_name,
        rect,
    }
}

impl ForegroundProvider for WinForegroundProvider {
    fn foreground(&self) -> Option<ForegroundWindowInfo> {
        // SAFETY: `GetForegroundWindow` takes no pointers and returns null when no window is active.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        Some(window_info_for_hwnd(hwnd))
    }

    fn is_rule_window_open(&self, rule: &TargetWindowRule) -> Option<bool> {
        if rule.is_unrestricted() {
            return Some(true);
        }
        let mut ctx = EnumSearchCtx { rule, found: false };
        // SAFETY: `EnumWindows` is synchronous and invokes `enum_rule_window_proc` on the current
        // thread with `lparam` pointing to our live stack `EnumSearchCtx`.
        let res = unsafe {
            EnumWindows(
                Some(enum_rule_window_proc),
                LPARAM(&mut ctx as *mut EnumSearchCtx<'_> as isize),
            )
        };
        if ctx.found {
            Some(true)
        } else if res.is_ok() {
            Some(false)
        } else {
            None
        }
    }
}

fn query_process_basename(pid: u32) -> Option<String> {
    // SAFETY: Requests minimal read-only query access; gracefully returns `None` for
    // protected or elevated processes rather than failing or elevating.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut path_buf = [0u16; 520];
    let mut size = path_buf.len() as u32;
    // SAFETY: `handle` is an open process handle and `path_buf`/`size` are valid writable buffers.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path_buf.as_mut_ptr()),
            &mut size,
        )
    }
    .is_ok();
    // SAFETY: `handle` was returned by `OpenProcess` and is closed exactly once here.
    let _ = unsafe { CloseHandle(handle) };

    if !ok || size == 0 {
        return None;
    }
    let len = (size as usize).min(path_buf.len());
    let full = String::from_utf16_lossy(&path_buf[..len]);
    let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}
