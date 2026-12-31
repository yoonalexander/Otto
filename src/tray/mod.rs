//! Native Win32 system tray icon wrapper (`Shell_NotifyIconW`).
//!
//! All `unsafe` tray calls live in this module with `// SAFETY:` comments.

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HICON, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TrackPopupMenu, WM_APP,
};
use windows::core::PCWSTR;

use crate::automation::control::Phase;

/// Custom window message sent by the shell for tray-icon interactions.
pub const WM_TRAY_ICON: u32 = WM_APP + 1;
/// Tray context menu command: restore/show the main window.
pub const MENU_OPEN_OTTO: usize = 2001;
/// Tray context menu command: exit Otto cleanly.
pub const MENU_EXIT_OTTO: usize = 2002;
/// Tray context menu command: start (or resume when paused) automation.
pub const MENU_START: usize = 2003;
/// Tray context menu command: pause running automation.
pub const MENU_PAUSE: usize = 2004;
/// Tray context menu command: stop active automation.
pub const MENU_STOP: usize = 2005;
/// Base tray context menu command ID for quick profile switching (`2100..2164`).
/// Kept distinct from `MENU_OPEN_OTTO..=MENU_STOP` (`2001..=2005`) and profile context IDs (`3001..`).
pub const MENU_PROFILE_BASE: usize = 2100;
/// Maximum number of profiles displayed in the tray submenu.
pub const MAX_TRAY_PROFILES: usize = 64;

/// Maps a tray `WM_COMMAND` menu ID to its profile index if within range.
pub const fn profile_index_from_menu_id(cmd: usize, profile_count: usize) -> Option<usize> {
    let capped = if profile_count > MAX_TRAY_PROFILES {
        MAX_TRAY_PROFILES
    } else {
        profile_count
    };
    if cmd >= MENU_PROFILE_BASE && cmd < MENU_PROFILE_BASE + capped {
        Some(cmd - MENU_PROFILE_BASE)
    } else {
        None
    }
}

/// Enable/disable states for tray control menu items derived from engine [`Phase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuStates {
    pub start_enabled: bool,
    pub pause_enabled: bool,
    pub stop_enabled: bool,
}

/// Returns the plain-language tray tooltip text for `phase`.
pub const fn format_tray_tooltip(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "Otto — Ready",
        Phase::Running => "Otto — Running",
        Phase::Paused => "Otto — Paused",
        Phase::Stopping => "Otto — Stopping...",
        Phase::Faulted => "Otto — Fault",
    }
}

/// Computes enabled/grayed states for tray control items from the current [`Phase`].
pub const fn menu_item_states(phase: Phase) -> TrayMenuStates {
    match phase {
        Phase::Idle => TrayMenuStates {
            start_enabled: true,
            pause_enabled: false,
            stop_enabled: false,
        },
        Phase::Running => TrayMenuStates {
            start_enabled: false,
            pause_enabled: true,
            stop_enabled: true,
        },
        Phase::Paused => TrayMenuStates {
            start_enabled: true,
            pause_enabled: false,
            stop_enabled: true,
        },
        Phase::Stopping => TrayMenuStates {
            start_enabled: false,
            pause_enabled: false,
            stop_enabled: true,
        },
        Phase::Faulted => TrayMenuStates {
            start_enabled: false,
            pause_enabled: false,
            stop_enabled: false,
        },
    }
}

fn fill_tooltip(dest: &mut [u16], tooltip: &str) {
    let utf16: Vec<u16> = tooltip.encode_utf16().collect();
    let copy_len = utf16.len().min(dest.len().saturating_sub(1));
    dest[..copy_len].copy_from_slice(&utf16[..copy_len]);
    if copy_len < dest.len() {
        dest[copy_len] = 0;
    }
}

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
        fill_tooltip(&mut nid.szTip, tooltip);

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

    /// Updates the tray tooltip text (`NIM_MODIFY` + `NIF_TIP`).
    pub fn update_tooltip(&mut self, tooltip: &str) {
        if !self.added {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        fill_tooltip(&mut nid.szTip, tooltip);
        // SAFETY: `nid` is valid, properly sized, and identifies our registered tray icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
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

/// Shows the tray context menu with items enabled/disabled according to `phase`
/// and a `Profiles` submenu for quick Idle-only profile switching.
pub fn show_tray_menu(
    hwnd: HWND,
    phase: Phase,
    profile_names: &[String],
    active_index: Option<usize>,
) {
    // SAFETY: Creates a temporary popup menu handle owned by this function.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    let states = menu_item_states(phase);
    let open_label: Vec<u16> = "Open Otto\0".encode_utf16().collect();
    let profiles_label: Vec<u16> = "Profiles\0".encode_utf16().collect();
    let start_label: Vec<u16> = if phase == Phase::Paused {
        "Resume\0"
    } else {
        "Start\0"
    }
    .encode_utf16()
    .collect();
    let pause_label: Vec<u16> = "Pause\0".encode_utf16().collect();
    let stop_label: Vec<u16> = "Stop\0".encode_utf16().collect();
    let exit_label: Vec<u16> = "Exit Otto\0".encode_utf16().collect();

    let start_flags = if states.start_enabled {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    let pause_flags = if states.pause_enabled {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    let stop_flags = if states.stop_enabled {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };

    // SAFETY: `menu` is valid and all labels are NUL-terminated UTF-16 slices alive here.
    let _ = unsafe { AppendMenuW(menu, MF_STRING, MENU_OPEN_OTTO, PCWSTR(open_label.as_ptr())) };

    // Build `Profiles` submenu (owned by `menu` once attached via `MF_POPUP`).
    if !profile_names.is_empty()
        // SAFETY: Creates a submenu attached to `menu` below (or destroyed if attach fails).
        && let Ok(sub) = unsafe { CreatePopupMenu() }
    {
        let idle = phase == Phase::Idle;
        for (idx, name) in profile_names.iter().take(MAX_TRAY_PROFILES).enumerate() {
            let mut label: Vec<u16> = name.encode_utf16().collect();
            label.push(0);
            let mut flags = MF_STRING;
            if active_index == Some(idx) {
                flags |= MF_CHECKED;
            }
            if !idle {
                flags |= MF_GRAYED;
            }
            // SAFETY: `sub` is valid and `label` is NUL-terminated UTF-16.
            let _ =
                unsafe { AppendMenuW(sub, flags, MENU_PROFILE_BASE + idx, PCWSTR(label.as_ptr())) };
        }
        // SAFETY: Attaches `sub` as a popup submenu of `menu`; `DestroyMenu(menu)` frees both.
        if unsafe {
            AppendMenuW(
                menu,
                MF_POPUP,
                sub.0 as usize,
                PCWSTR(profiles_label.as_ptr()),
            )
        }
        .is_err()
        {
            // SAFETY: Attach failed, so destroy `sub` explicitly to avoid leaking it.
            let _ = unsafe { DestroyMenu(sub) };
        }
    }
    // SAFETY: Appends a standard menu separator.
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
    // SAFETY: `menu` is valid and `start_label` is NUL-terminated UTF-16.
    let _ = unsafe { AppendMenuW(menu, start_flags, MENU_START, PCWSTR(start_label.as_ptr())) };
    // SAFETY: `menu` is valid and `pause_label` is NUL-terminated UTF-16.
    let _ = unsafe { AppendMenuW(menu, pause_flags, MENU_PAUSE, PCWSTR(pause_label.as_ptr())) };
    // SAFETY: `menu` is valid and `stop_label` is NUL-terminated UTF-16.
    let _ = unsafe { AppendMenuW(menu, stop_flags, MENU_STOP, PCWSTR(stop_label.as_ptr())) };
    // SAFETY: Appends a standard menu separator.
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
    // SAFETY: `menu` is valid and `exit_label` is NUL-terminated UTF-16.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tray_tooltip_returns_distinct_clear_text_for_every_phase() {
        let phases = [
            Phase::Idle,
            Phase::Running,
            Phase::Paused,
            Phase::Stopping,
            Phase::Faulted,
        ];
        let mut seen = HashSet::new();
        for p in phases {
            let tip = format_tray_tooltip(p);
            assert!(tip.starts_with("Otto"));
            assert!(seen.insert(tip));
        }
        assert_eq!(seen.len(), 5);
    }

    #[test]
    fn tray_menu_item_states_match_phase_rules() {
        assert_eq!(
            menu_item_states(Phase::Idle),
            TrayMenuStates {
                start_enabled: true,
                pause_enabled: false,
                stop_enabled: false,
            }
        );
        assert_eq!(
            menu_item_states(Phase::Running),
            TrayMenuStates {
                start_enabled: false,
                pause_enabled: true,
                stop_enabled: true,
            }
        );
        assert_eq!(
            menu_item_states(Phase::Paused),
            TrayMenuStates {
                start_enabled: true,
                pause_enabled: false,
                stop_enabled: true,
            }
        );
        assert_eq!(
            menu_item_states(Phase::Stopping),
            TrayMenuStates {
                start_enabled: false,
                pause_enabled: false,
                stop_enabled: true,
            }
        );
        assert_eq!(
            menu_item_states(Phase::Faulted),
            TrayMenuStates {
                start_enabled: false,
                pause_enabled: false,
                stop_enabled: false,
            }
        );
    }

    #[test]
    fn profile_menu_id_mapping_bounds_and_no_collision() {
        assert_eq!(profile_index_from_menu_id(MENU_OPEN_OTTO, 5), None);
        assert_eq!(profile_index_from_menu_id(MENU_EXIT_OTTO, 5), None);
        assert_eq!(profile_index_from_menu_id(MENU_START, 5), None);
        assert_eq!(profile_index_from_menu_id(MENU_PAUSE, 5), None);
        assert_eq!(profile_index_from_menu_id(MENU_STOP, 5), None);
        assert_eq!(profile_index_from_menu_id(MENU_PROFILE_BASE, 3), Some(0));
        assert_eq!(
            profile_index_from_menu_id(MENU_PROFILE_BASE + 2, 3),
            Some(2)
        );
        assert_eq!(profile_index_from_menu_id(MENU_PROFILE_BASE + 3, 3), None);
        assert_eq!(
            profile_index_from_menu_id(MENU_PROFILE_BASE + MAX_TRAY_PROFILES - 1, 100),
            Some(MAX_TRAY_PROFILES - 1)
        );
        assert_eq!(
            profile_index_from_menu_id(MENU_PROFILE_BASE + MAX_TRAY_PROFILES, 100),
            None
        );
    }
}
