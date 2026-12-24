//! Native Win32 system tray icon wrapper (`Shell_NotifyIconW`).
//!
//! All `unsafe` tray calls live in this module with `// SAFETY:` comments.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, MF_STRING, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu, WM_APP,
};
use windows::core::PCWSTR;

/// Custom window message sent by the shell for tray-icon interactions.
pub const WM_TRAY_ICON: u32 = WM_APP + 1;
/// Tray context menu command: restore/show the main window.
pub const MENU_OPEN_OTTO: usize = 2001;
/// Tray context menu command: exit Otto cleanly.
pub const MENU_EXIT_OTTO: usize = 2002;

/// RAII handle for a Win32 system tray icon. Removes the icon on [`Drop`].
pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
    added: bool,
}

impl TrayIcon {
    /// Adds a tray icon associated with `hwnd` using `WM_TRAY_ICON`.
    pub fn add(hwnd: HWND, id: u32, icon: HICON, tooltip: &str) -> Result<Self, &'static str> {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: id,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            ..Default::default()
        };
        let utf16: Vec<u16> = tooltip.encode_utf16().collect();
        let copy_len = utf16.len().min(nid.szTip.len().saturating_sub(1));
        nid.szTip[..copy_len].copy_from_slice(&utf16[..copy_len]);

        // SAFETY: `nid` is a valid, properly sized `NOTIFYICONDATAW` with a NUL-terminated
        // tooltip buffer and a live `HWND`/`HICON`.
        if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            Ok(Self {
                hwnd,
                id,
                added: true,
            })
        } else {
            Err("Shell_NotifyIconW(NIM_ADD) failed")
        }
    }

    /// Removes the tray icon if it is currently registered (idempotent).
    pub fn remove(&mut self) {
        if !self.added {
            return;
        }
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            ..Default::default()
        };
        // SAFETY: `nid` identifies the tray icon previously added for `self.hwnd` and `self.id`.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
        self.added = false;
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Shows the tray context menu (`Open Otto`, `Exit Otto`) at the current cursor position.
pub fn show_tray_menu(hwnd: HWND) {
    // SAFETY: Creates a temporary popup menu handle owned by this function.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    let open_label: Vec<u16> = "Open Otto\0".encode_utf16().collect();
    let exit_label: Vec<u16> = "Exit Otto\0".encode_utf16().collect();
    // SAFETY: `menu` is valid and both label slices are NUL-terminated UTF-16 strings.
    let _ = unsafe { AppendMenuW(menu, MF_STRING, MENU_OPEN_OTTO, PCWSTR(open_label.as_ptr())) };
    // SAFETY: `menu` is valid and `exit_label` is a NUL-terminated UTF-16 string.
    let _ = unsafe { AppendMenuW(menu, MF_STRING, MENU_EXIT_OTTO, PCWSTR(exit_label.as_ptr())) };

    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid writable `POINT` on the stack.
    let _ = unsafe { GetCursorPos(&mut pt) };
    // SAFETY: Required by Win32 before `TrackPopupMenu` so clicking outside dismisses the menu.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    // SAFETY: `menu` and `hwnd` are valid; `WM_COMMAND` delivers the chosen menu ID to `hwnd`.
    let _ = unsafe {
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        )
    };
    // SAFETY: Destroys the temporary menu handle created above.
    let _ = unsafe { DestroyMenu(menu) };
}
