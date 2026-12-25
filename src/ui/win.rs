//! Native Win32 main window (`windows` crate only).
//!
//! Uses `GWLP_USERDATA` (`SetWindowLongPtrW` / `GetWindowLongPtrW`) — zero `static mut`.
//! Strictly message-driven (`GetMessageW` / `TranslateMessage` / `DispatchMessageW`):
//! zero `SetTimer` polling and zero continuous repaint. All `unsafe` Win32 calls live in
//! this module with `// SAFETY:` comments.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DEFAULT_GUI_FONT, DEFAULT_PITCH, DeleteObject, FF_DONTCARE, FillRect, GetStockObject, HBRUSH,
    HDC, HFONT, HGDIOBJ, InvalidateRect, OUT_DEFAULT_PRECIS, ScreenToClient, SetBkColor,
    SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, CB_ADDSTRING, CB_GETCURSEL,
    CB_RESETCONTENT, CB_SETCURSEL, CBN_SELCHANGE, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GW_CHILD, GW_HWNDNEXT, GWLP_USERDATA, GetClientRect,
    GetDlgItem, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HMENU,
    IDC_ARROW, IDC_CROSS, IDI_APPLICATION, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT,
    LB_SETCURSEL, LBN_SELCHANGE, LWA_ALPHA, LoadCursorW, LoadIconW, MB_ICONINFORMATION, MB_OK,
    MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, MoveWindow, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PostMessageW, PostQuitMessage, RegisterClassExW, SW_HIDE,
    SW_RESTORE, SW_SHOW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, TPM_LEFTALIGN, TPM_TOPALIGN, TrackPopupMenu,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_POWERBROADCAST,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFONT, WM_SIZE, WM_SYSKEYDOWN, WM_WTSSESSION_CHANGE,
    WM_XBUTTONDOWN, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_LAYERED, WS_EX_TOPMOST,
    WS_MINIMIZEBOX, WS_OVERLAPPED, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::PCWSTR;

use crate::app::{
    ActionTrigger, AppController, DEFAULT_CLICK_SPACING, EditableAction, EditableActionKind,
    LocalDateTime, MousePosMode, RunMode, STANDALONE_MODIFIER_KEY_LABEL, SystemPowerEvent,
    WallClock, duration_to_hmsms, parse_action_fields_with_modifiers, parse_clicks_str,
    parse_execution_options, parse_interval_hmsms, parse_mouse_action_fields_with_mode,
    parse_scroll_action_fields, parse_trigger_fields, parse_type_text_action_fields,
};
use crate::automation::control::Phase;
use crate::display::win::WinDisplayProvider;
use crate::display::{
    ColorMatchMode, DisplayProvider, FocusLossPolicy, MonitorTarget, PickerOutcome, PixelCondition,
    RgbColor, ScreenColorProvider, TargetWindowRule, WinForegroundProvider, WinScreenColorProvider,
    confirm_pick,
};
use crate::hotkeys::backend::{HotkeyEvent, hotkey_id, role_from_id};
use crate::hotkeys::conflict::{ControlHotkeyRole, HotkeyBinding, HotkeyModifiers};
use crate::hotkeys::win::HotkeyThreadHandle;
use crate::input::key::{Key, Modifier};
use crate::input::mouse::{MouseButton, MousePosition};
use crate::input::win::WinKeyboardSink;
use crate::input::win::mouse::{WinMouseSink, query_cursor_pos, query_virtual_desktop_bounds};
use crate::scheduler::clock::MonotonicClock;
use crate::tray::{
    MENU_EXIT_OTTO, MENU_OPEN_OTTO, MENU_PAUSE, MENU_START, MENU_STOP, TrayIcon, WM_TRAY_ICON,
    format_tray_tooltip, show_tray_menu,
};

use super::capture::{CaptureResult, evaluate_capture_key};
use super::instance::{InstanceError, SingleInstanceGuard};
use super::model::{
    SAMPLE_MODES, ThemeMode, format_pixel_condition_badge, format_target_app_badge,
};

/// Posted by the hotkey forwarder thread when a registered global hotkey fires.
/// Distinct from `crate::tray::WM_TRAY_ICON` (`WM_APP + 1`).
const WM_HOTKEY_EVENT: u32 = WM_APP + 2;

const ID_PROFILE_COMBO: usize = 1001;
const ID_MODE_COMBO: usize = 1002;
const ID_ACTION_LIST: usize = 1003;
const ID_BTN_START: usize = 1004;
const ID_BTN_PAUSE: usize = 1005;
const ID_BTN_STOP: usize = 1006;
const ID_BTN_TOGGLE_LOG: usize = 1007;
const ID_STATUS_LABEL: usize = 1008;
const ID_LOG_EDIT: usize = 1009;
const ID_KEY_COMBO: usize = 1010;
const ID_CHK_CTRL: usize = 1011;
const ID_CHK_SHIFT: usize = 1012;
const ID_CHK_ALT: usize = 1013;
const ID_CHK_WIN: usize = 1014;
const ID_EDIT_INTERVAL_H: usize = 1015;
const ID_EDIT_INTERVAL_M: usize = 1036;
const ID_EDIT_INTERVAL_S: usize = 1037;
const ID_EDIT_INTERVAL_MS: usize = 1038;
const ID_EDIT_HOLD: usize = 1016;
const ID_BTN_ADD: usize = 1017;
const ID_BTN_UPDATE: usize = 1018;
const ID_BTN_REMOVE: usize = 1019;
const ID_BTN_TOGGLE_ACTION: usize = 1020;
const ID_BTN_CAPTURE: usize = 1021;
const ID_BTN_PICK_POS: usize = 1022;
const ID_BTN_NEW_PROF: usize = 1023;
const ID_BTN_DEL_PROF: usize = 1024;
const ID_BTN_EXPORT: usize = 1025;
const ID_BTN_IMPORT: usize = 1026;
const ID_BTN_THEME: usize = 1027;
const ID_TYPE_COMBO: usize = 1028;
const ID_MOUSE_BTN_COMBO: usize = 1029;
const ID_MOUSE_POS_COMBO: usize = 1030;
const ID_EDIT_MOUSE_X: usize = 1031;
const ID_EDIT_MOUSE_Y: usize = 1032;
const ID_CHK_RESTORE_CURSOR: usize = 1033;
const ID_BTN_RESTORE_HELP: usize = 1035;
const ID_BTN_MOUSE_CAPTURE: usize = 1034;
const ID_EDIT_MOUSE_DX: usize = 1039;
const ID_EDIT_MOUSE_DY: usize = 1040;
const ID_WHEN_COMBO: usize = 1041;
const ID_EDIT_TRIGGER_TARGET: usize = 1042;
const ID_EDIT_TRIGGER_DELAY: usize = 1043;
const ID_BTN_RECOVER: usize = 1044;
const ID_BTN_RENAME_PROF: usize = 1045;
const ID_RENAME_EDIT: usize = 1046;
const ID_RENAME_OK: usize = 1047;
const ID_RENAME_CANCEL: usize = 1048;
const ID_EDIT_COUNTDOWN: usize = 1049;
const ID_EDIT_MAX_RUNS: usize = 1050;
const ID_EDIT_MAX_DUR: usize = 1051;
const ID_CHK_IMMEDIATE_FIRST: usize = 1052;
const ID_SCROLL_DIR_COMBO: usize = 1053;
const ID_EDIT_SCROLL_AMOUNT: usize = 1054;
const ID_EDIT_CLICKS: usize = 1055;
const ID_EDIT_TYPE_TEXT: usize = 1056;
const ID_BTN_TEST_ACTION: usize = 1057;
const ID_EDIT_ACTION_NAME: usize = 1058;
const ID_BTN_DUP_ACTION: usize = 1059;
const ID_BTN_MOVE_UP: usize = 1060;
const ID_BTN_MOVE_DOWN: usize = 1061;
const ID_BTN_PROF_MORE: usize = 1062;
const MENU_PROF_DUPLICATE: usize = 3001;
const MENU_PROF_TPL_KEEP_ACTIVE: usize = 3002;
const MENU_PROF_TPL_CLICKER: usize = 3003;
const MENU_PROF_TPL_REFRESH: usize = 3004;
const ID_BTN_UNDO: usize = 1063;
const ID_BTN_REDO: usize = 1064;
const ID_BTN_HOTKEYS: usize = 1065;
const ID_HK_TOGGLE_KEY: usize = 1066;
const ID_HK_TOGGLE_CTRL: usize = 1067;
const ID_HK_TOGGLE_SHIFT: usize = 1068;
const ID_HK_TOGGLE_ALT: usize = 1069;
const ID_HK_TOGGLE_WIN: usize = 1070;
const ID_HK_STOP_KEY: usize = 1071;
const ID_HK_STOP_CTRL: usize = 1072;
const ID_HK_STOP_SHIFT: usize = 1073;
const ID_HK_STOP_ALT: usize = 1074;
const ID_HK_STOP_WIN: usize = 1075;
const ID_HK_APPLY: usize = 1076;
const ID_HK_CANCEL: usize = 1077;
const ID_STATS_LABEL: usize = 1078;
const ID_BTN_TARGET_APP: usize = 1079;
const ID_TGT_PROC_EDIT: usize = 1080;
const ID_TGT_TITLE_EDIT: usize = 1081;
const ID_TGT_POLICY_COMBO: usize = 1082;
const ID_TGT_APPLY: usize = 1083;
const ID_TGT_CLEAR: usize = 1084;
const ID_TGT_CANCEL: usize = 1085;
const ID_BTN_PIXEL_COND: usize = 1086;
const ID_PX_X_EDIT: usize = 1087;
const ID_PX_Y_EDIT: usize = 1088;
const ID_PX_HEX_EDIT: usize = 1089;
const ID_PX_TOL_EDIT: usize = 1090;
const ID_PX_MODE_COMBO: usize = 1091;
const ID_PX_SAMPLE: usize = 1092;
const ID_PX_APPLY: usize = 1093;
const ID_PX_CLEAR: usize = 1094;
const ID_PX_CANCEL: usize = 1095;

const CBS_DROPDOWNLIST: u32 = 0x0003;
const LBS_NOTIFY: u32 = 0x0001;
const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;
const SIZE_MINIMIZED: usize = 1;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const SIDEBAR_W: i32 = 220;
const CANVAS_X: i32 = 240;

struct AppWindowState {
    controller: AppController,
    main_hwnd: HWND,
    profile_cb: HWND,
    mode_cb: HWND,
    list_hwnd: HWND,
    type_combo: HWND,
    action_name_edit: HWND,
    kb_key_label: HWND,
    key_combo: HWND,
    ctrl_label: HWND,
    cb_ctrl: HWND,
    shift_label: HWND,
    cb_shift: HWND,
    alt_label: HWND,
    cb_alt: HWND,
    win_label: HWND,
    cb_win: HWND,
    btn_capture: HWND,
    mouse_btn_label: HWND,
    mouse_btn_combo: HWND,
    mouse_clicks_label: HWND,
    mouse_clicks_edit: HWND,
    mouse_pos_combo: HWND,
    mouse_x_label: HWND,
    mouse_x_edit: HWND,
    mouse_y_label: HWND,
    mouse_y_edit: HWND,
    chk_restore_cursor: HWND,
    btn_restore_help: HWND,
    mouse_dx_label: HWND,
    mouse_dx_edit: HWND,
    mouse_dy_label: HWND,
    mouse_dy_edit: HWND,
    mouse_px_label: HWND,
    btn_mouse_capture: HWND,
    btn_pick_pos: HWND,
    scroll_dir_label: HWND,
    scroll_dir_combo: HWND,
    scroll_amount_label: HWND,
    scroll_amount_edit: HWND,
    scroll_hint_label: HWND,
    text_label: HWND,
    text_edit: HWND,
    text_hint_label: HWND,
    when_combo: HWND,
    trigger_target_label: HWND,
    trigger_target_edit: HWND,
    trigger_delay_label: HWND,
    trigger_delay_edit: HWND,
    interval_label: HWND,
    interval_h_edit: HWND,
    interval_h_unit: HWND,
    interval_m_edit: HWND,
    interval_m_unit: HWND,
    interval_s_edit: HWND,
    interval_s_unit: HWND,
    interval_ms_edit: HWND,
    interval_ms_unit: HWND,
    hold_edit: HWND,
    edit_countdown: HWND,
    edit_max_runs: HWND,
    edit_max_dur: HWND,
    chk_immediate_first: HWND,
    status_hwnd: HWND,
    log_hwnd: HWND,
    toggle_log_hwnd: HWND,
    btn_recover: HWND,
    btn_undo: HWND,
    btn_redo: HWND,
    btn_start: HWND,
    btn_stop: HWND,
    stats_hwnd: HWND,
    theme_btn_hwnd: HWND,
    profile_heading_hwnd: HWND,
    guard_target_label: HWND,
    guard_pixel_label: HWND,
    guard_hotkey_label: HWND,
    sidebar_statics: Vec<isize>,
    muted_statics: Vec<isize>,
    font_regular: HFONT,
    font_bold: HFONT,
    font_heading: HFONT,
    font_brand: HFONT,
    log_visible: bool,
    allow_exit: bool,
    last_actions: Vec<String>,
    last_profiles: Vec<String>,
    last_phase: Option<Phase>,
    last_picked_target: Option<MonitorTarget>,
    theme: ThemeMode,
    sidebar_brush: HBRUSH,
    border_brush: HBRUSH,
    bg_brush: HBRUSH,
    ctrl_bg_brush: HBRUSH,
    tray: Option<TrayIcon>,
    hotkey_thread: Option<HotkeyThreadHandle>,
    session_guard: Option<SessionNotificationGuard>,
}

struct WinWallClock;

impl WallClock for WinWallClock {
    fn local_now(&self) -> LocalDateTime {
        // SAFETY: `GetLocalTime` returns the current local system time by value.
        let st = unsafe { GetLocalTime() };
        LocalDateTime::new(
            i32::from(st.wYear),
            st.wMonth as u8,
            st.wDay as u8,
            st.wHour as u8,
            st.wMinute as u8,
            st.wSecond as u8,
        )
        .unwrap_or_else(|_| LocalDateTime::new(2026, 1, 1, 0, 0, 0).expect("valid fallback date"))
    }
}

struct SessionNotificationGuard {
    hwnd: HWND,
}

impl SessionNotificationGuard {
    fn register(hwnd: HWND) -> Result<Self, String> {
        // SAFETY: `hwnd` is a valid top-level window on the UI thread; registers for
        // `WM_WTSSESSION_CHANGE` notifications for the current session only.
        unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }
            .map(|()| Self { hwnd })
            .map_err(|e| e.to_string())
    }
}

impl Drop for SessionNotificationGuard {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: Unregisters the previously registered window before destruction.
            let _ = unsafe { WTSUnRegisterSessionNotification(self.hwnd) };
            self.hwnd = HWND::default();
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_font(hwnd: HWND, font: isize) {
    // SAFETY: Sends standard `WM_SETFONT` to a valid child control window.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_SETFONT,
            Some(WPARAM(font as usize)),
            Some(LPARAM(1)),
        )
    };
}

fn get_edit_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: `hwnd` is a valid EDIT control and `buf` is a writable UTF-16 slice.
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
}

fn is_checked(hwnd: HWND) -> bool {
    // SAFETY: `hwnd` is a valid checkbox BUTTON control.
    unsafe { SendMessageW(hwnd, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) }.0 as usize
        == BST_CHECKED
}

fn set_checked(hwnd: HWND, checked: bool) {
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
    // SAFETY: `hwnd` is a valid checkbox BUTTON control.
    let _ = unsafe { SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(state)), Some(LPARAM(0))) };
}

fn selected_list_index(hwnd: HWND) -> Option<usize> {
    // SAFETY: `hwnd` is a valid LISTBOX control.
    let idx = unsafe { SendMessageW(hwnd, LB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    if idx >= 0 { Some(idx as usize) } else { None }
}

fn sync_editor_visibility(st: &AppWindowState) {
    // SAFETY: `st.type_combo` is a valid COMBOBOX (`0 = Keyboard`, `1 = Mouse`, `2 = Scroll`, `3 = Mouse Move`).
    let type_sel = unsafe {
        SendMessageW(
            st.type_combo,
            CB_GETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    }
    .0;
    let is_kb = type_sel == 0;
    let is_mouse = type_sel == 1;
    let is_scroll = type_sel == 2;
    let is_move = type_sel == 3;
    let is_text = type_sel == 4;
    let is_pos_mode = is_mouse || is_move;
    let kb_show = if is_kb { SW_SHOW } else { SW_HIDE };
    let mouse_show = if is_mouse { SW_SHOW } else { SW_HIDE };
    let pos_show = if is_pos_mode { SW_SHOW } else { SW_HIDE };
    let scroll_show = if is_scroll { SW_SHOW } else { SW_HIDE };
    let text_show = if is_text { SW_SHOW } else { SW_HIDE };

    for hwnd in [
        st.kb_key_label,
        st.key_combo,
        st.ctrl_label,
        st.cb_ctrl,
        st.shift_label,
        st.cb_shift,
        st.alt_label,
        st.cb_alt,
        st.win_label,
        st.cb_win,
        st.btn_capture,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, kb_show) };
    }
    for hwnd in [
        st.mouse_btn_label,
        st.mouse_btn_combo,
        st.mouse_clicks_label,
        st.mouse_clicks_edit,
        st.btn_mouse_capture,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, mouse_show) };
    }
    for hwnd in [st.mouse_pos_combo, st.btn_pick_pos] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, pos_show) };
    }
    for hwnd in [
        st.scroll_dir_label,
        st.scroll_dir_combo,
        st.scroll_amount_label,
        st.scroll_amount_edit,
        st.scroll_hint_label,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, scroll_show) };
    }
    for hwnd in [st.text_label, st.text_edit, st.text_hint_label] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, text_show) };
    }

    // SAFETY: `st.mouse_pos_combo` is a valid COMBOBOX (`0 = Current`, `1 = Fixed`, `2 = Relative`).
    let pos_sel = unsafe {
        SendMessageW(
            st.mouse_pos_combo,
            CB_GETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    }
    .0;
    let fixed_show = if is_pos_mode && pos_sel == 1 {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let rel_show = if is_pos_mode && pos_sel == 2 {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let restore_show = if is_mouse && pos_sel == 1 {
        SW_SHOW
    } else {
        SW_HIDE
    };

    for hwnd in [
        st.mouse_x_label,
        st.mouse_x_edit,
        st.mouse_y_label,
        st.mouse_y_edit,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, fixed_show) };
    }
    for hwnd in [st.chk_restore_cursor, st.btn_restore_help] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, restore_show) };
    }
    for hwnd in [
        st.mouse_dx_label,
        st.mouse_dx_edit,
        st.mouse_dy_label,
        st.mouse_dy_edit,
        st.mouse_px_label,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, rel_show) };
    }

    // SAFETY: `st.when_combo` is a valid COMBOBOX (`0 = On interval`, `1 = Before #`, `2 = After #`).
    let when_sel = unsafe {
        SendMessageW(
            st.when_combo,
            CB_GETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    }
    .0;
    let is_interval = when_sel <= 0;
    let interval_show = if is_interval { SW_SHOW } else { SW_HIDE };
    let trigger_show = if is_interval { SW_HIDE } else { SW_SHOW };

    for hwnd in [
        st.trigger_target_label,
        st.trigger_target_edit,
        st.trigger_delay_label,
        st.trigger_delay_edit,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, trigger_show) };
    }
    for hwnd in [
        st.interval_label,
        st.interval_h_edit,
        st.interval_h_unit,
        st.interval_m_edit,
        st.interval_m_unit,
        st.interval_s_edit,
        st.interval_s_unit,
        st.interval_ms_edit,
        st.interval_ms_unit,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, interval_show) };
    }

    // SAFETY: Redraws main window cleanly after toggling overlapping controls so neither
    // Light nor Dark mode leaves visual artifacts.
    let _ = unsafe { InvalidateRect(Some(st.main_hwnd), None, true) };
}

fn parse_editor(st: &AppWindowState) -> Result<EditableAction, String> {
    // SAFETY: `st.when_combo` is a valid COMBOBOX (`0 = On interval`, `1 = Before #`, `2 = After #`).
    let when_sel = unsafe {
        SendMessageW(
            st.when_combo,
            CB_GETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    }
    .0;
    let mode_idx = if when_sel >= 0 { when_sel as usize } else { 0 };
    let trigger = parse_trigger_fields(
        mode_idx,
        &get_edit_text(st.trigger_target_edit),
        &get_edit_text(st.trigger_delay_edit),
    )?;
    let interval = if matches!(trigger, ActionTrigger::Interval) {
        parse_interval_hmsms(
            &get_edit_text(st.interval_h_edit),
            &get_edit_text(st.interval_m_edit),
            &get_edit_text(st.interval_s_edit),
            &get_edit_text(st.interval_ms_edit),
        )?
    } else {
        parse_interval_hmsms(
            &get_edit_text(st.interval_h_edit),
            &get_edit_text(st.interval_m_edit),
            &get_edit_text(st.interval_s_edit),
            &get_edit_text(st.interval_ms_edit),
        )
        .unwrap_or(Duration::ZERO)
    };
    let parsed_interval = if matches!(trigger, ActionTrigger::Interval) {
        interval
    } else {
        Duration::from_secs(1)
    };
    // SAFETY: `st.type_combo` is a valid COMBOBOX (`0 = Keyboard`, `1 = Mouse`).
    let type_sel = unsafe {
        SendMessageW(
            st.type_combo,
            CB_GETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    }
    .0;
    if type_sel == 1 {
        // SAFETY: `st.mouse_btn_combo` is a valid COMBOBOX populated from `MouseButton::ALL`.
        let btn_sel = unsafe {
            SendMessageW(
                st.mouse_btn_combo,
                CB_GETCURSEL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        }
        .0;
        let btn_label = if btn_sel >= 0 && (btn_sel as usize) < MouseButton::ALL.len() {
            MouseButton::ALL[btn_sel as usize].label()
        } else {
            ""
        };
        // SAFETY: `st.mouse_pos_combo` is a valid COMBOBOX (`0 = Current`, `1 = Fixed`, `2 = Relative`).
        let pos_sel = unsafe {
            SendMessageW(
                st.mouse_pos_combo,
                CB_GETCURSEL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        }
        .0;
        let (mode, x_or_dx, y_or_dy) = match pos_sel {
            1 => (
                MousePosMode::Fixed,
                get_edit_text(st.mouse_x_edit),
                get_edit_text(st.mouse_y_edit),
            ),
            2 => {
                // UI presents Cartesian Y (up+); internal screen coordinates are down+.
                let user_dy = get_edit_text(st.mouse_dy_edit);
                let screen_dy = match user_dy.trim().parse::<i32>() {
                    Ok(v) => v.saturating_neg().to_string(),
                    Err(_) => user_dy,
                };
                (
                    MousePosMode::Relative,
                    get_edit_text(st.mouse_dx_edit),
                    screen_dy,
                )
            }
            _ => (MousePosMode::Current, String::new(), String::new()),
        };
        let mut action = parse_mouse_action_fields_with_mode(
            btn_label,
            mode,
            &x_or_dx,
            &y_or_dy,
            is_checked(st.chk_restore_cursor),
            parsed_interval,
            &get_edit_text(st.hold_edit),
        )?;
        let clicks = parse_clicks_str(&get_edit_text(st.mouse_clicks_edit))?;
        if let EditableActionKind::Mouse {
            clicks: ref mut c,
            click_spacing: ref mut sp,
            ..
        } = action.kind
        {
            *c = clicks;
            *sp = DEFAULT_CLICK_SPACING;
        }
        action.interval = interval;
        return Ok(action.with_trigger(trigger));
    }

    if type_sel == 3 {
        // SAFETY: `st.mouse_pos_combo` is a valid COMBOBOX (`0 = Current`, `1 = Fixed`, `2 = Relative`).
        let pos_sel = unsafe {
            SendMessageW(
                st.mouse_pos_combo,
                CB_GETCURSEL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        }
        .0;
        let position = match pos_sel {
            1 => {
                let x: i32 = get_edit_text(st.mouse_x_edit)
                    .trim()
                    .parse()
                    .map_err(|_| "Mouse X coordinate must be a valid integer.".to_string())?;
                let y: i32 = get_edit_text(st.mouse_y_edit)
                    .trim()
                    .parse()
                    .map_err(|_| "Mouse Y coordinate must be a valid integer.".to_string())?;
                MousePosition::Fixed { x, y }
            }
            2 => {
                let dx: i32 = get_edit_text(st.mouse_dx_edit)
                    .trim()
                    .parse()
                    .map_err(|_| "Mouse dX offset must be a valid integer.".to_string())?;
                let user_dy: i32 = get_edit_text(st.mouse_dy_edit)
                    .trim()
                    .parse()
                    .map_err(|_| "Mouse dY offset must be a valid integer.".to_string())?;
                MousePosition::Relative {
                    dx,
                    dy: user_dy.saturating_neg(),
                }
            }
            _ => MousePosition::Current,
        };
        if matches!(trigger, ActionTrigger::Interval) && interval.is_zero() {
            return Err("Interval must be greater than 0 ms.".to_string());
        }
        return Ok(EditableAction::mouse_move(true, position, interval).with_trigger(trigger));
    }

    if type_sel == 4 {
        let text = get_edit_text(st.text_edit);
        let mut action = parse_type_text_action_fields(&text, parsed_interval, trigger)?;
        action.interval = interval;
        return Ok(action);
    }

    if type_sel == 2 {
        // SAFETY: `st.scroll_dir_combo` is a valid COMBOBOX (`Up`, `Down`, `Right`, `Left`).
        let dir_sel = unsafe {
            SendMessageW(
                st.scroll_dir_combo,
                CB_GETCURSEL,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        }
        .0;
        let dir_idx = if dir_sel >= 0 { dir_sel as usize } else { 0 };
        let mut action = parse_scroll_action_fields(
            dir_idx,
            &get_edit_text(st.scroll_amount_edit),
            parsed_interval,
            trigger,
        )?;
        action.interval = interval;
        return Ok(action);
    }

    // SAFETY: `st.key_combo` is a valid COMBOBOX (`0 = (Modifier only)`, `1.. = Key::ALL`).
    let sel =
        unsafe { SendMessageW(st.key_combo, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    let key_label = if sel == 0 {
        STANDALONE_MODIFIER_KEY_LABEL
    } else if sel > 0 && (sel as usize - 1) < Key::ALL.len() {
        Key::ALL[sel as usize - 1].label()
    } else {
        ""
    };
    let mut modifiers = Vec::new();
    for (cb, left, right) in [
        (st.cb_ctrl, Modifier::LeftCtrl, Modifier::RightCtrl),
        (st.cb_shift, Modifier::LeftShift, Modifier::RightShift),
        (st.cb_alt, Modifier::LeftAlt, Modifier::RightAlt),
        (st.cb_win, Modifier::LeftWin, Modifier::RightWin),
    ] {
        // SAFETY: `cb` is a valid `[Off | L | R]` COMBOBOX.
        let m_sel = unsafe { SendMessageW(cb, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
        match m_sel {
            1 => modifiers.push(left),
            2 => modifiers.push(right),
            _ => {}
        }
    }
    let mut action = parse_action_fields_with_modifiers(
        key_label,
        &modifiers,
        parsed_interval,
        &get_edit_text(st.hold_edit),
    )?;
    action.interval = interval;
    Ok(action.with_trigger(trigger))
}

fn set_mod_combo(cb: HWND, has_left: bool, has_right: bool) {
    let idx = if has_left {
        1
    } else if has_right {
        2
    } else {
        0
    };
    // SAFETY: `cb` is a valid `[Off | L | R]` COMBOBOX.
    let _ = unsafe { SendMessageW(cb, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0))) };
}

fn load_action_into_editor(st: &AppWindowState, index: usize) {
    let Some(item) = st.controller.actions().get(index) else {
        return;
    };
    let name_w = wide(item.name.as_deref().unwrap_or(""));
    // SAFETY: `st.action_name_edit` is a valid EDIT control and `name_w` is NUL-terminated UTF-16.
    let _ = unsafe { SetWindowTextW(st.action_name_edit, PCWSTR(name_w.as_ptr())) };
    match item.kind {
        EditableActionKind::Keyboard { chord } => {
            // SAFETY: Selects `Keyboard` (index 0) in `st.type_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.type_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(0)),
                )
            };
            if let Some(standalone) = chord.standalone_modifier() {
                // SAFETY: Index 0 is `(Modifier only)`.
                let _ = unsafe {
                    SendMessageW(st.key_combo, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)))
                };
                set_mod_combo(
                    st.cb_ctrl,
                    standalone == Modifier::LeftCtrl,
                    standalone == Modifier::RightCtrl,
                );
                set_mod_combo(
                    st.cb_shift,
                    standalone == Modifier::LeftShift,
                    standalone == Modifier::RightShift,
                );
                set_mod_combo(
                    st.cb_alt,
                    standalone == Modifier::LeftAlt,
                    standalone == Modifier::RightAlt,
                );
                set_mod_combo(
                    st.cb_win,
                    standalone == Modifier::LeftWin,
                    standalone == Modifier::RightWin,
                );
            } else {
                if let Some(primary) = chord.primary_key()
                    && let Some(pos) = Key::ALL.iter().position(|&k| k == primary)
                {
                    // SAFETY: `Key::ALL[pos]` lives at combo index `pos + 1`.
                    let _ = unsafe {
                        SendMessageW(
                            st.key_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(pos + 1)),
                            Some(LPARAM(0)),
                        )
                    };
                }
                let mods = chord.modifiers();
                set_mod_combo(
                    st.cb_ctrl,
                    mods.contains(Modifier::LeftCtrl),
                    mods.contains(Modifier::RightCtrl),
                );
                set_mod_combo(
                    st.cb_shift,
                    mods.contains(Modifier::LeftShift),
                    mods.contains(Modifier::RightShift),
                );
                set_mod_combo(
                    st.cb_alt,
                    mods.contains(Modifier::LeftAlt),
                    mods.contains(Modifier::RightAlt),
                );
                set_mod_combo(
                    st.cb_win,
                    mods.contains(Modifier::LeftWin),
                    mods.contains(Modifier::RightWin),
                );
            }
        }
        EditableActionKind::Mouse {
            button,
            position,
            restore_cursor,
            clicks,
            ..
        } => {
            // SAFETY: Selects `Mouse` (index 1) in `st.type_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.type_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(1)),
                    Some(LPARAM(0)),
                )
            };
            let cs = wide(&clicks.to_string());
            // SAFETY: `st.mouse_clicks_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.mouse_clicks_edit, PCWSTR(cs.as_ptr())) };
            if let Some(pos) = MouseButton::ALL.iter().position(|&b| b == button) {
                // SAFETY: `st.mouse_btn_combo` is a valid COMBOBOX populated from `MouseButton::ALL`.
                let _ = unsafe {
                    SendMessageW(
                        st.mouse_btn_combo,
                        CB_SETCURSEL,
                        Some(WPARAM(pos)),
                        Some(LPARAM(0)),
                    )
                };
            }
            match position {
                MousePosition::Current => {
                    // SAFETY: Selects `Current` (index 0) in `st.mouse_pos_combo`.
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(0)),
                            Some(LPARAM(0)),
                        )
                    };
                }
                MousePosition::Fixed { x, y } => {
                    // SAFETY: Selects `Fixed (X, Y)` (index 1) in `st.mouse_pos_combo`.
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(1)),
                            Some(LPARAM(0)),
                        )
                    };
                    let xs = wide(&x.to_string());
                    let ys = wide(&y.to_string());
                    // SAFETY: `mouse_x_edit` and `mouse_y_edit` are valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_x_edit, PCWSTR(xs.as_ptr())) };
                    // SAFETY: `mouse_y_edit` is a valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_y_edit, PCWSTR(ys.as_ptr())) };
                }
                MousePosition::Relative { dx, dy } => {
                    // SAFETY: Selects `Relative` (index 2) in `st.mouse_pos_combo`.
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(2)),
                            Some(LPARAM(0)),
                        )
                    };
                    let dxs = wide(&dx.to_string());
                    // Convert stored screen-space dy (down+) back to UI Cartesian Y (up+).
                    let dys = wide(&dy.saturating_neg().to_string());
                    // SAFETY: `mouse_dx_edit` and `mouse_dy_edit` are valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_dx_edit, PCWSTR(dxs.as_ptr())) };
                    // SAFETY: `mouse_dy_edit` is a valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_dy_edit, PCWSTR(dys.as_ptr())) };
                }
            }
            set_checked(st.chk_restore_cursor, restore_cursor);
        }
        EditableActionKind::MouseMove { position } => {
            // SAFETY: Selects `Mouse Move` (index 3) in `st.type_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.type_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(3)),
                    Some(LPARAM(0)),
                )
            };
            match position {
                MousePosition::Current => {
                    // SAFETY: Selects `Current` (index 0).
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(0)),
                            Some(LPARAM(0)),
                        )
                    };
                }
                MousePosition::Fixed { x, y } => {
                    // SAFETY: Selects `Fixed (X, Y)` (index 1).
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(1)),
                            Some(LPARAM(0)),
                        )
                    };
                    let xs = wide(&x.to_string());
                    let ys = wide(&y.to_string());
                    // SAFETY: Valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_x_edit, PCWSTR(xs.as_ptr())) };
                    // SAFETY: Valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_y_edit, PCWSTR(ys.as_ptr())) };
                }
                MousePosition::Relative { dx, dy } => {
                    // SAFETY: Selects `Relative` (index 2).
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(2)),
                            Some(LPARAM(0)),
                        )
                    };
                    let dxs = wide(&dx.to_string());
                    let dys = wide(&dy.saturating_neg().to_string());
                    // SAFETY: Valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_dx_edit, PCWSTR(dxs.as_ptr())) };
                    // SAFETY: Valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_dy_edit, PCWSTR(dys.as_ptr())) };
                }
            }
        }
        EditableActionKind::TypeText { ref text } => {
            // SAFETY: Selects `Type Text` (index 4) in `st.type_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.type_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(4)),
                    Some(LPARAM(0)),
                )
            };
            let ws = wide(text);
            // SAFETY: `st.text_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.text_edit, PCWSTR(ws.as_ptr())) };
        }
        EditableActionKind::Scroll { vertical, delta } => {
            // SAFETY: Selects `Scroll` (index 2) in `st.type_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.type_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(2)),
                    Some(LPARAM(0)),
                )
            };
            let dir_idx = match (vertical, delta >= 0) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            // SAFETY: `st.scroll_dir_combo` is a valid COMBOBOX.
            let _ = unsafe {
                SendMessageW(
                    st.scroll_dir_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(dir_idx)),
                    Some(LPARAM(0)),
                )
            };
            let amt = wide(&delta.unsigned_abs().to_string());
            // SAFETY: `st.scroll_amount_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.scroll_amount_edit, PCWSTR(amt.as_ptr())) };
        }
    }
    match item.trigger {
        ActionTrigger::Interval | ActionTrigger::Broken { .. } => {
            // SAFETY: Selects `On interval` (index 0) in `st.when_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.when_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(0)),
                )
            };
        }
        ActionTrigger::Before {
            target_index,
            delay,
        } => {
            // SAFETY: Selects `Before #` (index 1) in `st.when_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.when_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(1)),
                    Some(LPARAM(0)),
                )
            };
            let ts = wide(&(target_index + 1).to_string());
            let ds = wide(&(delay.as_millis() as u64).to_string());
            // SAFETY: `trigger_target_edit` and `trigger_delay_edit` are valid EDIT controls.
            let _ = unsafe { SetWindowTextW(st.trigger_target_edit, PCWSTR(ts.as_ptr())) };
            // SAFETY: `trigger_delay_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.trigger_delay_edit, PCWSTR(ds.as_ptr())) };
        }
        ActionTrigger::After {
            target_index,
            delay,
        } => {
            // SAFETY: Selects `After #` (index 2) in `st.when_combo`.
            let _ = unsafe {
                SendMessageW(
                    st.when_combo,
                    CB_SETCURSEL,
                    Some(WPARAM(2)),
                    Some(LPARAM(0)),
                )
            };
            let ts = wide(&(target_index + 1).to_string());
            let ds = wide(&(delay.as_millis() as u64).to_string());
            // SAFETY: `trigger_target_edit` and `trigger_delay_edit` are valid EDIT controls.
            let _ = unsafe { SetWindowTextW(st.trigger_target_edit, PCWSTR(ts.as_ptr())) };
            // SAFETY: `trigger_delay_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.trigger_delay_edit, PCWSTR(ds.as_ptr())) };
        }
    }
    let (h, m, s, ms) = duration_to_hmsms(item.interval);
    let hs = wide(&h.to_string());
    let mins = wide(&m.to_string());
    let secs = wide(&s.to_string());
    let mss = wide(&ms.to_string());
    // SAFETY: `interval_*_edit` are valid EDIT controls.
    let _ = unsafe { SetWindowTextW(st.interval_h_edit, PCWSTR(hs.as_ptr())) };
    // SAFETY: `interval_m_edit` is a valid EDIT control.
    let _ = unsafe { SetWindowTextW(st.interval_m_edit, PCWSTR(mins.as_ptr())) };
    // SAFETY: `interval_s_edit` is a valid EDIT control.
    let _ = unsafe { SetWindowTextW(st.interval_s_edit, PCWSTR(secs.as_ptr())) };
    // SAFETY: `interval_ms_edit` is a valid EDIT control.
    let _ = unsafe { SetWindowTextW(st.interval_ms_edit, PCWSTR(mss.as_ptr())) };
    let hold_s = wide(&format!("{}", item.hold.as_secs_f64()));
    // SAFETY: `hold_edit` is a valid EDIT control.
    let _ = unsafe { SetWindowTextW(st.hold_edit, PCWSTR(hold_s.as_ptr())) };
    sync_editor_visibility(st);
}

fn show_error(st: &mut AppWindowState, msg: String) {
    st.controller.log_error(msg.clone());
    let status = wide(&format!("Status: [ERROR] {msg}"));
    // SAFETY: `st.status_hwnd` is a valid STATIC control and `status` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(st.status_hwnd, PCWSTR(status.as_ptr())) };
    let log_text = wide(&st.controller.log_text());
    // SAFETY: `st.log_hwnd` is a valid EDIT control and `log_text` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(st.log_hwnd, PCWSTR(log_text.as_ptr())) };
}

fn sync_ui(state: &mut AppWindowState) {
    let profile_names: Vec<String> = state
        .controller
        .profiles()
        .profiles
        .iter()
        .map(|p| p.name.clone())
        .collect();
    if state.last_profiles != profile_names {
        // SAFETY: `state.profile_cb` is a valid COMBOBOX control.
        let _ = unsafe {
            SendMessageW(
                state.profile_cb,
                CB_RESETCONTENT,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        };
        for name in &profile_names {
            let s = wide(name);
            // SAFETY: `state.profile_cb` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
            let _ = unsafe {
                SendMessageW(
                    state.profile_cb,
                    CB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(s.as_ptr() as isize)),
                )
            };
        }
        state.last_profiles = profile_names;
    }
    if let Some(active_pos) = state
        .controller
        .profiles()
        .profiles
        .iter()
        .position(|p| p.id == state.controller.profiles().active_profile_id)
    {
        // SAFETY: Selects the active profile index in the live COMBOBOX.
        let _ = unsafe {
            SendMessageW(
                state.profile_cb,
                CB_SETCURSEL,
                Some(WPARAM(active_pos)),
                Some(LPARAM(0)),
            )
        };
    }

    let snap = state.controller.snapshot();
    if state.last_actions != snap.actions {
        let prev_sel = selected_list_index(state.list_hwnd);
        // SAFETY: `state.list_hwnd` is a valid LISTBOX control.
        let _ = unsafe {
            SendMessageW(
                state.list_hwnd,
                LB_RESETCONTENT,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            )
        };
        for row in &snap.actions {
            let s = wide(row);
            // SAFETY: `state.list_hwnd` is a valid LISTBOX and `s` is NUL-terminated UTF-16.
            let _ = unsafe {
                SendMessageW(
                    state.list_hwnd,
                    LB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(s.as_ptr() as isize)),
                )
            };
        }
        if let Some(sel) = prev_sel
            && sel < snap.actions.len()
        {
            // SAFETY: Restores previous valid selection index.
            let _ = unsafe {
                SendMessageW(
                    state.list_hwnd,
                    LB_SETCURSEL,
                    Some(WPARAM(sel)),
                    Some(LPARAM(0)),
                )
            };
        }
        state.last_actions = snap.actions;
    }

    let status = wide(&snap.status_text);
    // SAFETY: `state.status_hwnd` is a valid STATIC control and `status` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(state.status_hwnd, PCWSTR(status.as_ptr())) };

    if state.last_phase != Some(snap.phase) {
        if let Some(ref mut tray) = state.tray {
            tray.update_tooltip(format_tray_tooltip(snap.phase));
        }
        // SAFETY: Valid child BUTTON control; enabled only when recovering from `Phase::Faulted`.
        let _ = unsafe { EnableWindow(state.btn_recover, snap.phase == Phase::Faulted) };
        state.last_phase = Some(snap.phase);
    }
    // SAFETY: Valid child BUTTON controls; enabled only while Idle with available history.
    let _ = unsafe { EnableWindow(state.btn_undo, snap.phase == Phase::Idle && snap.can_undo) };
    // SAFETY: Valid child BUTTON control; enabled only while Idle with available redo history.
    let _ = unsafe { EnableWindow(state.btn_redo, snap.phase == Phase::Idle && snap.can_redo) };
    let start_label = wide(&format!(
        "Start/Pause ({})",
        state.controller.hotkey_label(ControlHotkeyRole::Toggle)
    ));
    // SAFETY: `state.btn_start` is a valid BUTTON control and buffer is NUL-terminated UTF-16.
    let _ = unsafe { SetWindowTextW(state.btn_start, PCWSTR(start_label.as_ptr())) };
    let stop_label = wide(&format!(
        "Stop ({})",
        state
            .controller
            .hotkey_label(ControlHotkeyRole::EmergencyStop)
    ));
    // SAFETY: `state.btn_stop` is a valid BUTTON control and buffer is NUL-terminated UTF-16.
    let _ = unsafe { SetWindowTextW(state.btn_stop, PCWSTR(stop_label.as_ptr())) };

    let log_text = wide(&state.controller.log_text());
    // SAFETY: `state.log_hwnd` is a valid EDIT control and `log_text` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(state.log_hwnd, PCWSTR(log_text.as_ptr())) };
    let stats_text = wide(&snap.stats.format_summary());
    // SAFETY: `state.stats_hwnd` is a valid STATIC control and `stats_text` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(state.stats_hwnd, PCWSTR(stats_text.as_ptr())) };
    let heading_text = wide(&state.controller.profiles().active_profile().name);
    // SAFETY: `state.profile_heading_hwnd` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(state.profile_heading_hwnd, PCWSTR(heading_text.as_ptr())) };
    let target_badge = wide(&format_target_app_badge(state.controller.target_rule()));
    // SAFETY: `state.guard_target_label` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(state.guard_target_label, PCWSTR(target_badge.as_ptr())) };
    let pixel_badge = wide(&format_pixel_condition_badge(
        state.controller.pixel_condition(),
    ));
    // SAFETY: `state.guard_pixel_label` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(state.guard_pixel_label, PCWSTR(pixel_badge.as_ptr())) };
    let hk_badge = wide(&format!(
        "{} / {}",
        state.controller.hotkey_label(ControlHotkeyRole::Toggle),
        state
            .controller
            .hotkey_label(ControlHotkeyRole::EmergencyStop)
    ));
    // SAFETY: `state.guard_hotkey_label` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(state.guard_hotkey_label, PCWSTR(hk_badge.as_ptr())) };
    let theme_lbl = wide(&format!("Theme: {}", state.theme.label()));
    // SAFETY: `state.theme_btn_hwnd` is a valid BUTTON control.
    let _ = unsafe { SetWindowTextW(state.theme_btn_hwnd, PCWSTR(theme_lbl.as_ptr())) };
}

fn window_state_mut<'a>(hwnd: HWND) -> Option<&'a mut AppWindowState> {
    // SAFETY: Reads the pointer previously stored via `SetWindowLongPtrW(GWLP_USERDATA)`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppWindowState;
    // SAFETY: The pointer stays valid for the lifetime of the message loop until cleared
    // after `GetMessageW` exits.
    unsafe { ptr.as_mut() }
}

#[allow(clippy::too_many_arguments)]
fn create_child(
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    parent: HWND,
    id: usize,
    hinstance: HINSTANCE,
    font: isize,
) -> HWND {
    let cls = wide(class);
    let txt = wide(text);
    // SAFETY: Creates a standard Win32 child control owned by `parent` on the UI thread.
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(cls.as_ptr()),
            PCWSTR(txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as *mut _)),
            Some(hinstance),
            None,
        )
    }
    .unwrap_or_default();
    set_font(hwnd, font);
    hwnd
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: `GetKeyState` has no pointer parameters or preconditions.
    (unsafe { GetKeyState(i32::from(vk.0)) } as u16 & 0x8000) != 0
}

unsafe extern "system" fn capture_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // SAFETY: Reads parent HWND stored in `GWLP_USERDATA` for this capture popup.
            let main_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
            let vk = VIRTUAL_KEY(wparam.0 as u16);
            let extended = (lparam.0 & (1 << 24)) != 0;
            let ctrl = key_down(VK_CONTROL);
            let shift = key_down(VK_SHIFT);
            let alt = key_down(VK_MENU);
            let win = key_down(VK_LWIN) || key_down(VK_RWIN);
            if let Some(result) = evaluate_capture_key(vk, extended, ctrl, shift, alt, win) {
                let main_hwnd = HWND(main_raw as *mut _);
                if let Some(st) = window_state_mut(main_hwnd) {
                    match result {
                        CaptureResult::Captured {
                            key,
                            ctrl,
                            shift,
                            alt,
                            win,
                        } => {
                            if let Some(pos) = Key::ALL.iter().position(|&k| k == key) {
                                // SAFETY: `Key::ALL[pos]` lives at combo index `pos + 1`.
                                let _ = unsafe {
                                    SendMessageW(
                                        st.key_combo,
                                        CB_SETCURSEL,
                                        Some(WPARAM(pos + 1)),
                                        Some(LPARAM(0)),
                                    )
                                };
                            }
                            set_mod_combo(st.cb_ctrl, ctrl, false);
                            set_mod_combo(st.cb_shift, shift, false);
                            set_mod_combo(st.cb_alt, alt, false);
                            set_mod_combo(st.cb_win, win, false);
                            st.controller
                                .log_info(format!("Captured key: {}", key.label()));
                            sync_ui(st);
                        }
                        CaptureResult::Cancelled => {
                            st.controller.log_info("Key capture cancelled.");
                            sync_ui(st);
                        }
                    }
                }
                // SAFETY: Closes the capture popup window once capture completes or cancels.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: Closes the capture popup window cleanly without exiting Otto.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_capture_window(owner: HWND) {
    // SAFETY: Queries the current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    let class_name = wide("OttoKeyCaptureWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(capture_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if class is already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Press a key or chord… (Esc to cancel)");
    // SAFETY: Creates a small owned capture popup window that receives keyboard focus.
    let Ok(cap_hwnd) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            380,
            100,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in capture window's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(cap_hwnd, GWLP_USERDATA, owner.0 as isize) };
    // SAFETY: Focuses the capture popup window so it receives `WM_KEYDOWN` directly.
    let _ = unsafe { SetForegroundWindow(cap_hwnd) };
    let _ = unsafe { SetFocus(Some(cap_hwnd)) };
}

unsafe extern "system" fn mouse_capture_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let captured = match msg {
        WM_LBUTTONDOWN => Some(MouseButton::Left),
        WM_RBUTTONDOWN => Some(MouseButton::Right),
        WM_MBUTTONDOWN => Some(MouseButton::Middle),
        WM_XBUTTONDOWN => match (wparam.0 >> 16) & 0xFFFF {
            1 => Some(MouseButton::X1),
            2 => Some(MouseButton::X2),
            _ => None,
        },
        _ => None,
    };
    if let Some(button) = captured {
        // SAFETY: Reads parent HWND stored in `GWLP_USERDATA` for this capture popup.
        let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
        if let Some(st) = window_state_mut(owner) {
            if let Some(pos) = MouseButton::ALL.iter().position(|&b| b == button) {
                // SAFETY: `st.mouse_btn_combo` is a valid COMBOBOX populated from `MouseButton::ALL`.
                let _ = unsafe {
                    SendMessageW(
                        st.mouse_btn_combo,
                        CB_SETCURSEL,
                        Some(WPARAM(pos)),
                        Some(LPARAM(0)),
                    )
                };
            }
            st.controller
                .log_info(format!("Captured mouse button: {}", button.label()));
            sync_ui(st);
        }
        // SAFETY: Closes the mouse capture popup window once capture completes.
        let _ = unsafe { DestroyWindow(hwnd) };
        return LRESULT(0);
    }
    match msg {
        WM_KEYDOWN if VIRTUAL_KEY(wparam.0 as u16) == VK_ESCAPE => {
            // SAFETY: Reads parent HWND stored in `GWLP_USERDATA` for this capture popup.
            let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
            if let Some(st) = window_state_mut(owner) {
                st.controller.log_info("Mouse button capture cancelled.");
                sync_ui(st);
            }
            // SAFETY: Closes the mouse capture popup cleanly.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: Closes the mouse capture popup cleanly without exiting Otto.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_mouse_capture_window(owner: HWND) {
    // SAFETY: Queries the current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    let class_name = wide("OttoMouseCaptureWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(mouse_capture_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if class is already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Press a mouse button… (Esc to cancel)");
    // SAFETY: Creates a small owned capture popup window that receives mouse clicks directly.
    let Ok(cap_hwnd) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            380,
            120,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in capture window's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(cap_hwnd, GWLP_USERDATA, owner.0 as isize) };
    // SAFETY: Focuses the capture popup window so `Esc` and button presses arrive directly.
    let _ = unsafe { SetForegroundWindow(cap_hwnd) };
    let _ = unsafe { SetFocus(Some(cap_hwnd)) };
}

unsafe extern "system" fn picker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            // SAFETY: Reads owner HWND stored in overlay's `GWLP_USERDATA`.
            let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
            if let Ok((x, y)) = query_cursor_pos() {
                let monitors = WinDisplayProvider::new().monitors().unwrap_or_default();
                let outcome = confirm_pick(x, y, &monitors);
                if let Some(st) = window_state_mut(owner)
                    && let PickerOutcome::Picked { x, y, target } = outcome
                {
                    let desc = match &target {
                        Some(t) => format!(
                            "Picked position ({x}, {y}) on {} (rel {}, {}). Ready to Add/Update mouse action.",
                            t.monitor_id, t.rel_x, t.rel_y
                        ),
                        None => {
                            format!(
                                "Picked position ({x}, {y}) (outside known monitor bounds). Ready to Add/Update mouse action."
                            )
                        }
                    };
                    // SAFETY: Switches editor Type dropdown to `Mouse` (index 1).
                    let _ = unsafe {
                        SendMessageW(
                            st.type_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(1)),
                            Some(LPARAM(0)),
                        )
                    };
                    // SAFETY: Switches Position dropdown to `Fixed (X, Y)` (index 1).
                    let _ = unsafe {
                        SendMessageW(
                            st.mouse_pos_combo,
                            CB_SETCURSEL,
                            Some(WPARAM(1)),
                            Some(LPARAM(0)),
                        )
                    };
                    let xs = wide(&x.to_string());
                    let ys = wide(&y.to_string());
                    // SAFETY: `mouse_x_edit` and `mouse_y_edit` are valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_x_edit, PCWSTR(xs.as_ptr())) };
                    // SAFETY: `mouse_y_edit` is a valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_y_edit, PCWSTR(ys.as_ptr())) };
                    st.last_picked_target = target;
                    st.controller.log_info(desc);
                    sync_editor_visibility(st);
                    sync_ui(st);
                }
            }
            // SAFETY: Closes overlay without clicking through to the underlying window.
            let _ = unsafe { DestroyWindow(hwnd) };
            // SAFETY: Restores focus to the main window.
            let _ = unsafe { ShowWindow(owner, SW_RESTORE) };
            let _ = unsafe { SetForegroundWindow(owner) };
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            // SAFETY: Reads owner HWND stored in overlay's `GWLP_USERDATA`.
            let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
            if let Some(st) = window_state_mut(owner) {
                st.controller.log_info("Position pick cancelled.");
                sync_ui(st);
            }
            // SAFETY: Closes overlay cleanly on right-click cancel.
            let _ = unsafe { DestroyWindow(hwnd) };
            let _ = unsafe { ShowWindow(owner, SW_RESTORE) };
            let _ = unsafe { SetForegroundWindow(owner) };
            LRESULT(0)
        }
        WM_KEYDOWN if VIRTUAL_KEY(wparam.0 as u16) == VK_ESCAPE => {
            // SAFETY: Reads owner HWND stored in overlay's `GWLP_USERDATA`.
            let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
            if let Some(st) = window_state_mut(owner) {
                st.controller.log_info("Position pick cancelled.");
                sync_ui(st);
            }
            // SAFETY: Closes overlay cleanly on Escape cancel.
            let _ = unsafe { DestroyWindow(hwnd) };
            let _ = unsafe { ShowWindow(owner, SW_RESTORE) };
            let _ = unsafe { SetForegroundWindow(owner) };
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: Closes overlay cleanly without exiting Otto.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn rename_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                ID_RENAME_OK => {
                    // SAFETY: Reads owner HWND stored in dialog's `GWLP_USERDATA`.
                    let owner = HWND(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut _);
                    // SAFETY: Retrieves our child EDIT control by ID.
                    let edit = unsafe { GetDlgItem(Some(hwnd), ID_RENAME_EDIT as i32) };
                    if let (Ok(edit_hwnd), Some(st)) = (edit, window_state_mut(owner)) {
                        let new_name = get_edit_text(edit_hwnd);
                        if let Err(err) = st.controller.rename_active_profile(&new_name) {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    // SAFETY: Closes rename popup cleanly.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                ID_RENAME_CANCEL => {
                    // SAFETY: Closes rename popup cleanly without modifying profile name.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                // SAFETY: Delegates unhandled notifications to default procedure.
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes rename popup without exiting Otto.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn spawn_hotkey_thread(
    hwnd: HWND,
    bindings: Vec<HotkeyBinding>,
    control_opt: Option<std::sync::Arc<crate::automation::control::Control>>,
) -> Result<HotkeyThreadHandle, String> {
    let (hotkey_tx, hotkey_rx) = mpsc::channel();
    let handle = HotkeyThreadHandle::spawn(bindings, hotkey_tx).map_err(|e| e.to_string())?;
    let hwnd_raw = hwnd.0 as isize;
    let _ = thread::Builder::new()
        .name("otto-hotkey-forward".to_string())
        .spawn(move || {
            while let Ok(HotkeyEvent::Pressed(role)) = hotkey_rx.recv() {
                // Cancel immediately on the forwarder thread before waking the UI thread.
                if role == ControlHotkeyRole::EmergencyStop
                    && let Some(ref control) = control_opt
                {
                    let cur_gen = control.snapshot().run_gen;
                    if cur_gen > 0 {
                        control.request_cancel(cur_gen);
                    }
                }
                let target = HWND(hwnd_raw as *mut _);
                // SAFETY: Posts a custom notification message to the main window; safe
                // if the window is already being destroyed (Win32 returns an error).
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_HOTKEY_EVENT,
                        WPARAM(hotkey_id(role) as usize),
                        LPARAM(0),
                    )
                };
            }
        });
    Ok(handle)
}

fn read_hotkey_row(
    dlg: HWND,
    key_id: usize,
    ctrl_id: usize,
    shift_id: usize,
    alt_id: usize,
    win_id: usize,
) -> Option<(Key, HotkeyModifiers)> {
    // SAFETY: Queries valid dialog child controls.
    let key_cb = unsafe { GetDlgItem(Some(dlg), key_id as i32) }.ok()?;
    // SAFETY: Gets selected index from COMBOBOX.
    let sel = unsafe { SendMessageW(key_cb, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    let key = *Key::ALL.get(usize::try_from(sel).ok()?)?;
    let is_checked = |id: usize| -> bool {
        // SAFETY: Queries valid checkbox child control.
        let Ok(cb) = (unsafe { GetDlgItem(Some(dlg), id as i32) }) else {
            return false;
        };
        // SAFETY: Reads checkbox state.
        unsafe { SendMessageW(cb, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))) }.0
            == BST_CHECKED as isize
    };
    Some((
        key,
        HotkeyModifiers {
            ctrl: is_checked(ctrl_id),
            alt: is_checked(alt_id),
            shift: is_checked(shift_id),
            win: is_checked(win_id),
        },
    ))
}

unsafe extern "system" fn hotkeys_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_HK_APPLY => {
                    // SAFETY: Owner HWND was stored in `GWLP_USERDATA` on creation.
                    let owner_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                    let owner = HWND(owner_raw as *mut _);
                    let Some((toggle_key, toggle_mods)) = read_hotkey_row(
                        hwnd,
                        ID_HK_TOGGLE_KEY,
                        ID_HK_TOGGLE_CTRL,
                        ID_HK_TOGGLE_SHIFT,
                        ID_HK_TOGGLE_ALT,
                        ID_HK_TOGGLE_WIN,
                    ) else {
                        return LRESULT(0);
                    };
                    let Some((stop_key, stop_mods)) = read_hotkey_row(
                        hwnd,
                        ID_HK_STOP_KEY,
                        ID_HK_STOP_CTRL,
                        ID_HK_STOP_SHIFT,
                        ID_HK_STOP_ALT,
                        ID_HK_STOP_WIN,
                    ) else {
                        return LRESULT(0);
                    };
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        let old_bindings = st.controller.hotkeys().to_vec();
                        let res = st
                            .controller
                            .update_hotkey_binding(
                                ControlHotkeyRole::Toggle,
                                toggle_key,
                                toggle_mods,
                            )
                            .and_then(|_| {
                                st.controller.update_hotkey_binding(
                                    ControlHotkeyRole::EmergencyStop,
                                    stop_key,
                                    stop_mods,
                                )
                            });
                        match res {
                            Ok(new_bindings) => {
                                // Drop old hotkey thread before registering new bindings.
                                let _ = st.hotkey_thread.take();
                                match spawn_hotkey_thread(
                                    owner,
                                    new_bindings,
                                    st.controller.control(),
                                ) {
                                    Ok(handle) => {
                                        st.hotkey_thread = Some(handle);
                                        st.controller.set_emergency_stop_available(true, None);
                                        sync_ui(st);
                                        // SAFETY: Closes the hotkeys dialog cleanly after apply.
                                        let _ = unsafe { DestroyWindow(hwnd) };
                                    }
                                    Err(reg_err) => {
                                        // Roll back cleanly to previous bindings.
                                        st.controller.set_hotkeys(old_bindings.clone());
                                        match spawn_hotkey_thread(
                                            owner,
                                            old_bindings,
                                            st.controller.control(),
                                        ) {
                                            Ok(restored) => {
                                                st.hotkey_thread = Some(restored);
                                                st.controller
                                                    .set_emergency_stop_available(true, None);
                                            }
                                            Err(restore_err) => {
                                                st.controller.set_emergency_stop_available(
                                                    false,
                                                    Some(restore_err),
                                                );
                                            }
                                        }
                                        show_error(
                                            st,
                                            format!(
                                                "Could not register hotkey ({reg_err}); restored previous bindings."
                                            ),
                                        );
                                        sync_ui(st);
                                    }
                                }
                            }
                            Err(err) => {
                                // Restore previous bindings if second update failed after first succeeded.
                                st.controller.set_hotkeys(old_bindings);
                                show_error(st, err.to_string());
                                sync_ui(st);
                            }
                        }
                    }
                    LRESULT(0)
                }
                ID_HK_CANCEL => {
                    // SAFETY: Closes the hotkeys dialog without applying changes.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                _ => LRESULT(0),
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes the hotkeys dialog cleanly on title-bar X.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_hotkeys_window(owner: HWND, bindings: &[HotkeyBinding]) {
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Retrieves default GUI font stock object.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as isize;
    let class_name = wide("OttoHotkeysWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(hotkeys_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Global Hotkeys");
    // SAFETY: Creates a compact owned popup window for rebinding global hotkeys.
    let Ok(dlg) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            400,
            195,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in hotkeys dialog's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, owner.0 as isize) };

    let populate_row = |y: i32,
                        label: &str,
                        binding: Option<&HotkeyBinding>,
                        key_id: usize,
                        ctrl_id: usize,
                        shift_id: usize,
                        alt_id: usize,
                        win_id: usize| {
        create_child(
            "STATIC",
            label,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            14,
            y + 4,
            110,
            20,
            dlg,
            0,
            hinstance,
            font,
        );
        let cb = create_child(
            "COMBOBOX",
            "",
            WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
            WINDOW_EX_STYLE(0),
            126,
            y,
            120,
            220,
            dlg,
            key_id,
            hinstance,
            font,
        );
        for key in Key::ALL {
            let s = wide(key.label());
            // SAFETY: `cb` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
            let _ = unsafe {
                SendMessageW(
                    cb,
                    CB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(s.as_ptr() as isize)),
                )
            };
        }
        let default_key = binding.map(|b| b.key).unwrap_or(Key::F8);
        let key_idx = Key::ALL.iter().position(|&k| k == default_key).unwrap_or(0);
        // SAFETY: Selects the active hotkey key.
        let _ = unsafe { SendMessageW(cb, CB_SETCURSEL, Some(WPARAM(key_idx)), Some(LPARAM(0))) };

        let mods = binding.map(|b| b.modifiers).unwrap_or_default();
        let make_chk = |x: i32, my: i32, lbl: &str, id: usize, checked: bool| {
            let chk = create_child(
                "BUTTON",
                lbl,
                WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
                WINDOW_EX_STYLE(0),
                x,
                my,
                52,
                20,
                dlg,
                id,
                hinstance,
                font,
            );
            // SAFETY: Initializes checkbox state from active hotkey binding.
            let _ = unsafe {
                SendMessageW(
                    chk,
                    BM_SETCHECK,
                    Some(WPARAM(if checked { BST_CHECKED } else { BST_UNCHECKED })),
                    Some(LPARAM(0)),
                )
            };
        };
        make_chk(126, y + 28, "Ctrl", ctrl_id, mods.ctrl);
        make_chk(180, y + 28, "Shift", shift_id, mods.shift);
        make_chk(238, y + 28, "Alt", alt_id, mods.alt);
        make_chk(288, y + 28, "Win", win_id, mods.win);
    };

    let toggle_b = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::Toggle);
    let stop_b = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::EmergencyStop);

    populate_row(
        14,
        "Start / Pause:",
        toggle_b,
        ID_HK_TOGGLE_KEY,
        ID_HK_TOGGLE_CTRL,
        ID_HK_TOGGLE_SHIFT,
        ID_HK_TOGGLE_ALT,
        ID_HK_TOGGLE_WIN,
    );
    populate_row(
        70,
        "Emergency Stop:",
        stop_b,
        ID_HK_STOP_KEY,
        ID_HK_STOP_CTRL,
        ID_HK_STOP_SHIFT,
        ID_HK_STOP_ALT,
        ID_HK_STOP_WIN,
    );

    create_child(
        "BUTTON",
        "Apply",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        214,
        126,
        74,
        26,
        dlg,
        ID_HK_APPLY,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Cancel",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        296,
        126,
        74,
        26,
        dlg,
        ID_HK_CANCEL,
        hinstance,
        font,
    );
}

unsafe extern "system" fn color_sample_overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            // SAFETY: Target dialog HWND was stored in `GWLP_USERDATA` on creation.
            let dlg_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
            let dlg = HWND(dlg_raw as *mut _);
            let pos = query_cursor_pos().ok();
            // CRITICAL: Hide and destroy the semi-transparent overlay BEFORE sampling
            // so the overlay never tints the sampled RGB pixel color.
            // SAFETY: Hides and destroys this overlay window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = DestroyWindow(hwnd);
            }
            if let Some((sx, sy)) = pos {
                let sampled = WinScreenColorProvider::new().pixel_at(sx, sy);
                // SAFETY: Populates valid child EDIT controls on the owning dialog.
                unsafe {
                    if let Ok(x_ed) = GetDlgItem(Some(dlg), ID_PX_X_EDIT as i32) {
                        let w = wide(&sx.to_string());
                        let _ = SetWindowTextW(x_ed, PCWSTR(w.as_ptr()));
                    }
                    if let Ok(y_ed) = GetDlgItem(Some(dlg), ID_PX_Y_EDIT as i32) {
                        let w = wide(&sy.to_string());
                        let _ = SetWindowTextW(y_ed, PCWSTR(w.as_ptr()));
                    }
                    if let Some(rgb) = sampled
                        && let Ok(h_ed) = GetDlgItem(Some(dlg), ID_PX_HEX_EDIT as i32)
                    {
                        let w = wide(&rgb.to_hex());
                        let _ = SetWindowTextW(h_ed, PCWSTR(w.as_ptr()));
                    }
                    let _ = ShowWindow(dlg, SW_SHOW);
                    let _ = SetForegroundWindow(dlg);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_RBUTTONDOWN => {
            if msg == WM_RBUTTONDOWN || (wparam.0 as u16) == VK_ESCAPE.0 {
                // SAFETY: Target dialog HWND was stored in `GWLP_USERDATA` on creation.
                let dlg_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                let dlg = HWND(dlg_raw as *mut _);
                // SAFETY: Cancels overlay and restores dialog.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                    let _ = ShowWindow(dlg, SW_SHOW);
                    let _ = SetForegroundWindow(dlg);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_color_sample_overlay(dlg: HWND) {
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Loads standard crosshair cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();
    let class_name = wide("OttoColorSampleOverlay");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(color_sample_overlay_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_WINDOWTEXT.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly.
    let _ = unsafe { RegisterClassExW(&wc) };

    let bounds = query_virtual_desktop_bounds()
        .map(|b| (b.left, b.top, b.width, b.height))
        .unwrap_or((0, 0, 1920, 1080));
    // SAFETY: Hides dialog so user can click underneath, then shows topmost overlay.
    let _ = unsafe { ShowWindow(dlg, SW_HIDE) };
    let Ok(overlay) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP | WS_VISIBLE,
            bounds.0,
            bounds.1,
            bounds.2,
            bounds.3,
            Some(dlg),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        // SAFETY: Restores dialog if overlay creation failed.
        let _ = unsafe { ShowWindow(dlg, SW_SHOW) };
        return;
    };
    // SAFETY: Stores dialog HWND in overlay's `GWLP_USERDATA` and sets translucent alpha.
    unsafe {
        SetWindowLongPtrW(overlay, GWLP_USERDATA, dlg.0 as isize);
        let _ = SetLayeredWindowAttributes(overlay, COLORREF(0), 60, LWA_ALPHA);
        let _ = SetForegroundWindow(overlay);
        let _ = SetFocus(Some(overlay));
    }
}

unsafe extern "system" fn pixel_cond_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_PX_SAMPLE => {
                    open_color_sample_overlay(hwnd);
                    LRESULT(0)
                }
                ID_PX_APPLY | ID_PX_CLEAR => {
                    // SAFETY: Owner HWND was stored in `GWLP_USERDATA` on creation.
                    let owner_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                    let owner = HWND(owner_raw as *mut _);
                    // SAFETY: Retrieves live `AppWindowState` pointer from owner.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively.
                        let st = unsafe { &mut *st_ptr };
                        if id == ID_PX_CLEAR {
                            match st.controller.set_pixel_condition(None) {
                                Ok(()) => {
                                    st.controller.log_info("Pixel condition cleared.");
                                    sync_ui(st);
                                    // SAFETY: Closes dialog after clearing.
                                    let _ = unsafe { DestroyWindow(hwnd) };
                                }
                                Err(err) => show_error(st, err.to_string()),
                            }
                        } else {
                            let parse_res = (|| -> Result<PixelCondition, String> {
                                // SAFETY: Queries valid dialog child EDIT/COMBOBOX controls.
                                let x_str = unsafe { GetDlgItem(Some(hwnd), ID_PX_X_EDIT as i32) }
                                    .map(get_edit_text)
                                    .unwrap_or_default();
                                // SAFETY: Queries valid dialog child EDIT control.
                                let y_str = unsafe { GetDlgItem(Some(hwnd), ID_PX_Y_EDIT as i32) }
                                    .map(get_edit_text)
                                    .unwrap_or_default();
                                // SAFETY: Queries valid dialog child EDIT control.
                                let hex_str =
                                    unsafe { GetDlgItem(Some(hwnd), ID_PX_HEX_EDIT as i32) }
                                        .map(get_edit_text)
                                        .unwrap_or_default();
                                // SAFETY: Queries valid dialog child EDIT control.
                                let tol_str =
                                    unsafe { GetDlgItem(Some(hwnd), ID_PX_TOL_EDIT as i32) }
                                        .map(get_edit_text)
                                        .unwrap_or_default();
                                // SAFETY: Queries valid dialog child COMBOBOX.
                                let mode_idx =
                                    unsafe { GetDlgItem(Some(hwnd), ID_PX_MODE_COMBO as i32) }
                                        .map(|cb| {
                                            // SAFETY: Reads selected index.
                                            unsafe {
                                                SendMessageW(
                                                    cb,
                                                    CB_GETCURSEL,
                                                    Some(WPARAM(0)),
                                                    Some(LPARAM(0)),
                                                )
                                            }
                                            .0
                                        })
                                        .unwrap_or(0);
                                let x: i32 = x_str
                                    .trim()
                                    .parse()
                                    .map_err(|_| "X must be a valid integer.".to_string())?;
                                let y: i32 = y_str
                                    .trim()
                                    .parse()
                                    .map_err(|_| "Y must be a valid integer.".to_string())?;
                                let color = RgbColor::from_hex(&hex_str)?;
                                let tolerance: u8 = tol_str
                                    .trim()
                                    .parse()
                                    .map_err(|_| "Tolerance must be 0-255.".to_string())?;
                                let mode = if mode_idx == 1 {
                                    ColorMatchMode::NotEquals
                                } else {
                                    ColorMatchMode::Equals
                                };
                                Ok(PixelCondition {
                                    x,
                                    y,
                                    color,
                                    tolerance,
                                    mode,
                                })
                            })();
                            match parse_res {
                                Ok(cond) => match st.controller.set_pixel_condition(Some(cond)) {
                                    Ok(()) => {
                                        st.controller.log_info(format!(
                                            "Pixel condition set: {}.",
                                            cond.summary()
                                        ));
                                        sync_ui(st);
                                        // SAFETY: Closes dialog after applying.
                                        let _ = unsafe { DestroyWindow(hwnd) };
                                    }
                                    Err(err) => show_error(st, err.to_string()),
                                },
                                Err(msg) => show_error(st, msg),
                            }
                        }
                    }
                    LRESULT(0)
                }
                ID_PX_CANCEL => {
                    // SAFETY: Closes dialog without applying changes.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                _ => LRESULT(0),
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes dialog cleanly on title-bar X.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_pixel_cond_window(owner: HWND, current: Option<&PixelCondition>) {
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Retrieves default GUI font stock object.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as isize;
    let class_name = wide("OttoPixelConditionWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(pixel_cond_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Pixel Color Condition");
    // SAFETY: Creates compact owned popup dialog.
    let Ok(dlg) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            370,
            200,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in dialog's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, owner.0 as isize) };

    let x_s = current
        .map(|c| c.x.to_string())
        .unwrap_or_else(|| "0".to_string());
    let y_s = current
        .map(|c| c.y.to_string())
        .unwrap_or_else(|| "0".to_string());
    let hex_s = current
        .map(|c| c.color.to_hex())
        .unwrap_or_else(|| "#FFFFFF".to_string());
    let tol_s = current
        .map(|c| c.tolerance.to_string())
        .unwrap_or_else(|| "10".to_string());

    create_child(
        "STATIC",
        "X:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        18,
        20,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    create_child(
        "EDIT",
        &x_s,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        36,
        14,
        70,
        24,
        dlg,
        ID_PX_X_EDIT,
        hinstance,
        font,
    );
    create_child(
        "STATIC",
        "Y:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        118,
        18,
        20,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    create_child(
        "EDIT",
        &y_s,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        140,
        14,
        70,
        24,
        dlg,
        ID_PX_Y_EDIT,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Sample",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        224,
        13,
        114,
        26,
        dlg,
        ID_PX_SAMPLE,
        hinstance,
        font,
    );

    create_child(
        "STATIC",
        "Color (#RRGGBB):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        54,
        108,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    create_child(
        "EDIT",
        &hex_s,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        124,
        50,
        90,
        24,
        dlg,
        ID_PX_HEX_EDIT,
        hinstance,
        font,
    );
    create_child(
        "STATIC",
        "Tol:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        224,
        54,
        28,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    create_child(
        "EDIT",
        &tol_s,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        254,
        50,
        84,
        24,
        dlg,
        ID_PX_TOL_EDIT,
        hinstance,
        font,
    );

    create_child(
        "STATIC",
        "Mode:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        90,
        44,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    let mode_cb = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        62,
        86,
        120,
        100,
        dlg,
        ID_PX_MODE_COMBO,
        hinstance,
        font,
    );
    for m in ColorMatchMode::ALL {
        let s = wide(m.label());
        // SAFETY: Valid COMBOBOX and NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                mode_cb,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    let m_idx = match current.map(|c| c.mode).unwrap_or_default() {
        ColorMatchMode::Equals => 0,
        ColorMatchMode::NotEquals => 1,
    };
    // SAFETY: Selects active mode.
    let _ = unsafe { SendMessageW(mode_cb, CB_SETCURSEL, Some(WPARAM(m_idx)), Some(LPARAM(0))) };

    create_child(
        "BUTTON",
        "Apply",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        108,
        126,
        72,
        26,
        dlg,
        ID_PX_APPLY,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Clear",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        186,
        126,
        72,
        26,
        dlg,
        ID_PX_CLEAR,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Cancel",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        264,
        126,
        74,
        26,
        dlg,
        ID_PX_CANCEL,
        hinstance,
        font,
    );
}

unsafe extern "system" fn target_app_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_TGT_APPLY | ID_TGT_CLEAR => {
                    // SAFETY: Owner HWND was stored in `GWLP_USERDATA` on creation.
                    let owner_raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                    let owner = HWND(owner_raw as *mut _);
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        if id == ID_TGT_CLEAR {
                            match st.controller.set_target_rule(None) {
                                Ok(()) => {
                                    st.controller
                                        .log_info("Target app cleared (runs on any window).");
                                    sync_ui(st);
                                    // SAFETY: Closes dialog after clearing rule.
                                    let _ = unsafe { DestroyWindow(hwnd) };
                                }
                                Err(err) => show_error(st, err.to_string()),
                            }
                        } else {
                            // SAFETY: Queries valid dialog child controls.
                            let proc_raw =
                                unsafe { GetDlgItem(Some(hwnd), ID_TGT_PROC_EDIT as i32) }
                                    .map(get_edit_text)
                                    .unwrap_or_default();
                            // SAFETY: Queries valid dialog child controls.
                            let title_raw =
                                unsafe { GetDlgItem(Some(hwnd), ID_TGT_TITLE_EDIT as i32) }
                                    .map(get_edit_text)
                                    .unwrap_or_default();
                            // SAFETY: Queries valid dialog policy combo box.
                            let policy_idx =
                                unsafe { GetDlgItem(Some(hwnd), ID_TGT_POLICY_COMBO as i32) }
                                    .map(|cb| {
                                        // SAFETY: Reads selected index from COMBOBOX.
                                        unsafe {
                                            SendMessageW(
                                                cb,
                                                CB_GETCURSEL,
                                                Some(WPARAM(0)),
                                                Some(LPARAM(0)),
                                            )
                                        }
                                        .0
                                    })
                                    .unwrap_or(0);
                            let on_focus_loss = match policy_idx {
                                1 => FocusLossPolicy::Pause,
                                2 => FocusLossPolicy::Stop,
                                _ => FocusLossPolicy::Skip,
                            };
                            let proc_opt = {
                                let t = proc_raw.trim();
                                if t.is_empty() {
                                    None
                                } else {
                                    Some(t.to_string())
                                }
                            };
                            let title_opt = {
                                let t = title_raw.trim();
                                if t.is_empty() {
                                    None
                                } else {
                                    Some(t.to_string())
                                }
                            };
                            let rule = if proc_opt.is_none() && title_opt.is_none() {
                                None
                            } else {
                                Some(TargetWindowRule {
                                    title_contains: title_opt.clone(),
                                    process_name: proc_opt.clone(),
                                    on_focus_loss,
                                })
                            };
                            match st.controller.set_target_rule(rule) {
                                Ok(()) => {
                                    if proc_opt.is_none() && title_opt.is_none() {
                                        st.controller
                                            .log_info("Target app cleared (runs on any window).");
                                    } else {
                                        let desc = match (&proc_opt, &title_opt) {
                                            (Some(p), Some(t)) => {
                                                format!("{p} + title '{t}'")
                                            }
                                            (Some(p), None) => p.clone(),
                                            (None, Some(t)) => format!("title '{t}'"),
                                            (None, None) => unreachable!(),
                                        };
                                        st.controller.log_info(format!(
                                            "Target app set: {desc} (on focus loss: {}).",
                                            on_focus_loss.label()
                                        ));
                                    }
                                    sync_ui(st);
                                    // SAFETY: Closes dialog after applying rule.
                                    let _ = unsafe { DestroyWindow(hwnd) };
                                }
                                Err(err) => show_error(st, err.to_string()),
                            }
                        }
                    }
                    LRESULT(0)
                }
                ID_TGT_CANCEL => {
                    // SAFETY: Closes the target-app dialog without applying changes.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                _ => LRESULT(0),
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes the target-app dialog cleanly on title-bar X.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_target_app_window(owner: HWND, current: Option<&TargetWindowRule>) {
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Retrieves default GUI font stock object.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as isize;
    let class_name = wide("OttoTargetAppWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(target_app_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Target App (Focus Protection)");
    // SAFETY: Creates a compact owned popup window for configuring target-window focus protection.
    let Ok(dlg) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            390,
            210,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in target-app dialog's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, owner.0 as isize) };

    create_child(
        "STATIC",
        "Process (e.g. notepad.exe):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        14,
        240,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    let proc_initial = current
        .and_then(|r| r.process_name.as_deref())
        .unwrap_or("");
    create_child(
        "EDIT",
        proc_initial,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        14,
        34,
        346,
        24,
        dlg,
        ID_TGT_PROC_EDIT,
        hinstance,
        font,
    );

    create_child(
        "STATIC",
        "Title contains:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        64,
        240,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    let title_initial = current
        .and_then(|r| r.title_contains.as_deref())
        .unwrap_or("");
    create_child(
        "EDIT",
        title_initial,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        14,
        84,
        346,
        24,
        dlg,
        ID_TGT_TITLE_EDIT,
        hinstance,
        font,
    );

    create_child(
        "STATIC",
        "On focus loss:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        118,
        96,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    let policy_cb = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        114,
        114,
        110,
        120,
        dlg,
        ID_TGT_POLICY_COMBO,
        hinstance,
        font,
    );
    for p in FocusLossPolicy::ALL {
        let s = wide(p.label());
        // SAFETY: `policy_cb` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                policy_cb,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    let policy_idx = match current.map(|r| r.on_focus_loss).unwrap_or_default() {
        FocusLossPolicy::Skip => 0,
        FocusLossPolicy::Pause => 1,
        FocusLossPolicy::Stop => 2,
    };
    // SAFETY: Selects the active focus-loss policy.
    let _ = unsafe {
        SendMessageW(
            policy_cb,
            CB_SETCURSEL,
            Some(WPARAM(policy_idx)),
            Some(LPARAM(0)),
        )
    };

    create_child(
        "BUTTON",
        "Apply",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        130,
        144,
        72,
        26,
        dlg,
        ID_TGT_APPLY,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Clear",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        208,
        144,
        72,
        26,
        dlg,
        ID_TGT_CLEAR,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Cancel",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        286,
        144,
        74,
        26,
        dlg,
        ID_TGT_CANCEL,
        hinstance,
        font,
    );
}

fn open_rename_profile_window(owner: HWND, current_name: &str) {
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Retrieves default GUI font stock object.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as isize;
    let class_name = wide("OttoRenameProfileWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(rename_wnd_proc),
        hInstance: hinstance,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Rename Profile");
    // SAFETY: Creates a compact owned popup window for entering a new profile name.
    let Ok(dlg) = (unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            320,
            132,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Stores owner HWND in rename dialog's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, owner.0 as isize) };

    create_child(
        "STATIC",
        "New profile name:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        14,
        14,
        260,
        20,
        dlg,
        0,
        hinstance,
        font,
    );
    let edit = create_child(
        "EDIT",
        current_name,
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        14,
        36,
        276,
        24,
        dlg,
        ID_RENAME_EDIT,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "OK",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        130,
        66,
        76,
        24,
        dlg,
        ID_RENAME_OK,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Cancel",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        214,
        66,
        76,
        24,
        dlg,
        ID_RENAME_CANCEL,
        hinstance,
        font,
    );

    // SAFETY: Focuses rename popup and its edit box so user can type immediately.
    let _ = unsafe { SetForegroundWindow(dlg) };
    let _ = unsafe { SetFocus(Some(edit)) };
}

fn open_picker_overlay(owner: HWND) {
    let Ok(bounds) = query_virtual_desktop_bounds() else {
        if let Some(st) = window_state_mut(owner) {
            show_error(
                st,
                "Could not query virtual desktop bounds for position picker.".to_string(),
            );
        }
        return;
    };
    // SAFETY: Queries current module instance handle.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    // SAFETY: Loads standard crosshair cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();
    let class_name = wide("OttoPickerOverlayWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(picker_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let title = wide("Otto Position Picker");
    // SAFETY: Creates a topmost layered popup covering the entire virtual desktop so clicks
    // hit this overlay rather than underlying windows.
    let Ok(overlay) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            bounds.left,
            bounds.top,
            bounds.width,
            bounds.height,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };
    // SAFETY: Applies semi-transparency to the newly created layered overlay.
    let _ = unsafe { SetLayeredWindowAttributes(overlay, COLORREF(0), 110, LWA_ALPHA) };
    // SAFETY: Stores owner HWND in overlay's `GWLP_USERDATA`.
    unsafe { SetWindowLongPtrW(overlay, GWLP_USERDATA, owner.0 as isize) };
    // SAFETY: Focuses overlay so `Esc` cancels immediately.
    let _ = unsafe { SetForegroundWindow(overlay) };
    let _ = unsafe { SetFocus(Some(overlay)) };
}

fn apply_theme(st: &mut AppWindowState, hwnd: HWND) {
    let palette = st.theme.palette();
    for brush in [
        &mut st.sidebar_brush,
        &mut st.border_brush,
        &mut st.bg_brush,
        &mut st.ctrl_bg_brush,
    ] {
        if !brush.0.is_null() {
            // SAFETY: Deletes our previously created solid theme brush.
            let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
        }
    }
    // SAFETY: Creates new solid brushes for the active theme palette.
    st.sidebar_brush = unsafe { CreateSolidBrush(COLORREF(palette.sidebar_bg_rgb)) };
    // SAFETY: Creates new solid divider border brush.
    st.border_brush = unsafe { CreateSolidBrush(COLORREF(palette.border_rgb)) };
    // SAFETY: Creates new solid main canvas background brush.
    st.bg_brush = unsafe { CreateSolidBrush(COLORREF(palette.bg_rgb)) };
    // SAFETY: Creates new solid control background brush.
    st.ctrl_bg_brush = unsafe { CreateSolidBrush(COLORREF(palette.control_bg_rgb)) };
    let label = wide(&format!("Theme: {}", st.theme.label()));
    // SAFETY: Updates the theme toggle button label.
    let _ = unsafe { SetWindowTextW(st.theme_btn_hwnd, PCWSTR(label.as_ptr())) };
    // SAFETY: Requests repaint of the main window and child controls.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            let notify = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if let Some(st) = window_state_mut(hwnd) {
                match cmd {
                    ID_PROFILE_COMBO if notify == CBN_SELCHANGE => {
                        // SAFETY: Reads selected index from live profile COMBOBOX.
                        let sel = unsafe {
                            SendMessageW(
                                st.profile_cb,
                                CB_GETCURSEL,
                                Some(WPARAM(0)),
                                Some(LPARAM(0)),
                            )
                        }
                        .0;
                        if sel >= 0
                            && let Some(prof) = st.controller.profiles().profiles.get(sel as usize)
                        {
                            let id = prof.id.clone();
                            if let Err(err) = st.controller.select_profile(&id) {
                                show_error(st, err.to_string());
                            } else {
                                sync_ui(st);
                            }
                        }
                    }
                    ID_MODE_COMBO if notify == CBN_SELCHANGE => {
                        // SAFETY: Reads selected index from mode COMBOBOX.
                        let sel = unsafe {
                            SendMessageW(st.mode_cb, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)))
                        }
                        .0;
                        let target_mode = match sel {
                            0 => RunMode::Interval,
                            1 => RunMode::Sequence,
                            _ => RunMode::Scheduled,
                        };
                        if let Err(err) = st.controller.set_mode(target_mode) {
                            show_error(st, err.to_string());
                            let prev = match st.controller.mode() {
                                RunMode::Interval => 0,
                                RunMode::Sequence => 1,
                                RunMode::Scheduled => 2,
                            };
                            // SAFETY: Reverts selection on error.
                            let _ = unsafe {
                                SendMessageW(
                                    st.mode_cb,
                                    CB_SETCURSEL,
                                    Some(WPARAM(prev)),
                                    Some(LPARAM(0)),
                                )
                            };
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_PROF_MORE => {
                        // SAFETY: `GetDlgItem` returns the valid `More` button child HWND.
                        let anchor = unsafe { GetDlgItem(Some(hwnd), ID_BTN_PROF_MORE as i32) }
                            .unwrap_or(hwnd);
                        let mut rect = RECT::default();
                        // SAFETY: `anchor` is a valid HWND and `rect` is writable.
                        let _ = unsafe { GetWindowRect(anchor, &mut rect) };
                        // SAFETY: Creates a temporary popup menu destroyed before returning.
                        if let Ok(menu) = unsafe { CreatePopupMenu() } {
                            let ren_lbl = wide("Rename Profile");
                            let dup_lbl = wide("Duplicate Profile");
                            let del_lbl = wide("Delete Profile");
                            let t1_lbl = wide("Template: Keep Active");
                            let t2_lbl = wide("Template: Fast Left Clicker");
                            let t3_lbl = wide("Template: Dashboard Refresh");
                            let imp_lbl = wide("Import Profile");
                            let exp_lbl = wide("Export Profile");
                            // SAFETY: `menu` is valid and all label buffers are NUL-terminated UTF-16.
                            unsafe {
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    ID_BTN_RENAME_PROF,
                                    PCWSTR(ren_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    MENU_PROF_DUPLICATE,
                                    PCWSTR(dup_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    ID_BTN_DEL_PROF,
                                    PCWSTR(del_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    MENU_PROF_TPL_KEEP_ACTIVE,
                                    PCWSTR(t1_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    MENU_PROF_TPL_CLICKER,
                                    PCWSTR(t2_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    MENU_PROF_TPL_REFRESH,
                                    PCWSTR(t3_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    ID_BTN_IMPORT,
                                    PCWSTR(imp_lbl.as_ptr()),
                                );
                                let _ = AppendMenuW(
                                    menu,
                                    MF_STRING,
                                    ID_BTN_EXPORT,
                                    PCWSTR(exp_lbl.as_ptr()),
                                );
                                let _ = TrackPopupMenu(
                                    menu,
                                    TPM_LEFTALIGN | TPM_TOPALIGN,
                                    rect.left,
                                    rect.bottom,
                                    None,
                                    hwnd,
                                    None,
                                );
                                let _ = DestroyMenu(menu);
                            }
                        }
                    }
                    MENU_PROF_DUPLICATE => match st.controller.duplicate_active_profile() {
                        Ok(_) => sync_ui(st),
                        Err(err) => show_error(st, err.to_string()),
                    },
                    MENU_PROF_TPL_KEEP_ACTIVE => {
                        match st.controller.create_profile_from_template(
                            crate::profiles::ProfileTemplate::KeepActive,
                        ) {
                            Ok(_) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    MENU_PROF_TPL_CLICKER => {
                        match st.controller.create_profile_from_template(
                            crate::profiles::ProfileTemplate::FastLeftClicker,
                        ) {
                            Ok(_) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    MENU_PROF_TPL_REFRESH => {
                        match st.controller.create_profile_from_template(
                            crate::profiles::ProfileTemplate::DashboardRefresh,
                        ) {
                            Ok(_) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_NEW_PROF => {
                        let name = st.controller.next_unused_profile_name();
                        if let Err(err) = st.controller.create_profile(&name) {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_RENAME_PROF => {
                        let current = st.controller.profiles().active_profile().name.clone();
                        open_rename_profile_window(hwnd, &current);
                    }
                    ID_BTN_DEL_PROF => {
                        if let Err(err) = st.controller.delete_active_profile() {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_EXPORT => {
                        let path = st.controller.default_export_path();
                        if let Err(err) = st.controller.export_active_profile_to_path(&path) {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_IMPORT => {
                        let path = st.controller.default_export_path();
                        if let Err(err) = st.controller.import_profile_from_file(&path) {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_THEME => {
                        st.theme = st.theme.toggle();
                        apply_theme(st, hwnd);
                    }
                    ID_ACTION_LIST if notify == LBN_SELCHANGE => {
                        if let Some(idx) = selected_list_index(st.list_hwnd) {
                            load_action_into_editor(st, idx);
                        }
                    }
                    ID_TYPE_COMBO if notify == CBN_SELCHANGE => {
                        sync_editor_visibility(st);
                    }
                    ID_MOUSE_POS_COMBO if notify == CBN_SELCHANGE => {
                        sync_editor_visibility(st);
                    }
                    ID_WHEN_COMBO if notify == CBN_SELCHANGE => {
                        sync_editor_visibility(st);
                    }
                    ID_BTN_ADD => match parse_editor(st) {
                        Ok(action) => {
                            let action = action.with_name(Some(get_edit_text(st.action_name_edit)));
                            match st.controller.add_action(action) {
                                Ok(_) => sync_ui(st),
                                Err(err) => show_error(st, err.to_string()),
                            }
                        }
                        Err(msg) => show_error(st, msg),
                    },
                    ID_BTN_UPDATE => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to update.".to_string());
                            return LRESULT(0);
                        };
                        match parse_editor(st) {
                            Ok(action) => {
                                let action =
                                    action.with_name(Some(get_edit_text(st.action_name_edit)));
                                match st.controller.update_action(idx, action) {
                                    Ok(()) => sync_ui(st),
                                    Err(err) => show_error(st, err.to_string()),
                                }
                            }
                            Err(msg) => show_error(st, msg),
                        }
                    }
                    ID_BTN_DUP_ACTION => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to duplicate.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.duplicate_action(idx) {
                            Ok(new_idx) => {
                                sync_ui(st);
                                // SAFETY: `st.list_hwnd` is a valid LISTBOX; selects duplicated row.
                                let _ = unsafe {
                                    SendMessageW(
                                        st.list_hwnd,
                                        LB_SETCURSEL,
                                        Some(WPARAM(new_idx)),
                                        Some(LPARAM(0)),
                                    )
                                };
                            }
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_MOVE_UP => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to move.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.move_action_up(idx) {
                            Ok(new_idx) => {
                                sync_ui(st);
                                // SAFETY: `st.list_hwnd` is a valid LISTBOX; follows moved row.
                                let _ = unsafe {
                                    SendMessageW(
                                        st.list_hwnd,
                                        LB_SETCURSEL,
                                        Some(WPARAM(new_idx)),
                                        Some(LPARAM(0)),
                                    )
                                };
                            }
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_MOVE_DOWN => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to move.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.move_action_down(idx) {
                            Ok(new_idx) => {
                                sync_ui(st);
                                // SAFETY: `st.list_hwnd` is a valid LISTBOX; follows moved row.
                                let _ = unsafe {
                                    SendMessageW(
                                        st.list_hwnd,
                                        LB_SETCURSEL,
                                        Some(WPARAM(new_idx)),
                                        Some(LPARAM(0)),
                                    )
                                };
                            }
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_UNDO => match st.controller.undo() {
                        Ok(_) => sync_ui(st),
                        Err(err) => show_error(st, err.to_string()),
                    },
                    ID_BTN_REDO => match st.controller.redo() {
                        Ok(_) => sync_ui(st),
                        Err(err) => show_error(st, err.to_string()),
                    },
                    ID_BTN_HOTKEYS => {
                        let bindings = st.controller.hotkeys().to_vec();
                        open_hotkeys_window(hwnd, &bindings);
                    }
                    ID_BTN_TARGET_APP => {
                        let current = st.controller.target_rule().cloned();
                        open_target_app_window(hwnd, current.as_ref());
                    }
                    ID_BTN_PIXEL_COND => {
                        let current = st.controller.pixel_condition().copied();
                        open_pixel_cond_window(hwnd, current.as_ref());
                    }
                    ID_BTN_REMOVE => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to remove.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.remove_action(idx) {
                            Ok(()) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_CAPTURE => {
                        open_capture_window(hwnd);
                    }
                    ID_BTN_MOUSE_CAPTURE => {
                        open_mouse_capture_window(hwnd);
                    }
                    ID_BTN_PICK_POS => {
                        open_picker_overlay(hwnd);
                    }
                    ID_BTN_TOGGLE_ACTION => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to enable/disable.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.toggle_action_enabled(idx) {
                            Ok(_) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_TEST_ACTION => {
                        let Some(idx) = selected_list_index(st.list_hwnd) else {
                            show_error(st, "Select an action to test.".to_string());
                            return LRESULT(0);
                        };
                        match st.controller.test_action(idx) {
                            Ok(_) => sync_ui(st),
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    ID_BTN_RESTORE_HELP => {
                        let msg = wide(
                            "When enabled on a Fixed Pos mouse click, Otto moves the cursor back \
                             to its previous position after clicking.\n\n\
                             If you physically move the mouse during the click or hold, Otto \
                             avoids overriding your movement.\n\n\
                             Note: This setting is saved with your profile; automatic runtime \
                             cursor restoration is planned in a future update.",
                        );
                        let title = wide("Restore cursor");
                        // SAFETY: Valid parent window handle and NUL-terminated UTF-16 strings.
                        let _ = unsafe {
                            MessageBoxW(
                                Some(hwnd),
                                PCWSTR(msg.as_ptr()),
                                PCWSTR(title.as_ptr()),
                                MB_OK | MB_ICONINFORMATION,
                            )
                        };
                    }
                    ID_BTN_START | MENU_START => {
                        let phase = st.controller.snapshot().phase;
                        let res = match phase {
                            Phase::Running => st.controller.pause(),
                            Phase::Paused => st.controller.resume(),
                            _ => match parse_execution_options(
                                &get_edit_text(st.edit_countdown),
                                &get_edit_text(st.edit_max_runs),
                                &get_edit_text(st.edit_max_dur),
                                is_checked(st.chk_immediate_first),
                            ) {
                                Ok(opts) => {
                                    let _ = st.controller.set_execution_options(opts);
                                    st.controller.start().map(|_| ())
                                }
                                Err(msg) => {
                                    show_error(st, msg);
                                    return LRESULT(0);
                                }
                            },
                        };
                        if let Err(err) = res {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                    ID_BTN_PAUSE | MENU_PAUSE => {
                        let _ = st.controller.pause();
                        sync_ui(st);
                    }
                    ID_BTN_STOP | MENU_STOP => {
                        st.controller.stop();
                        sync_ui(st);
                    }
                    ID_BTN_RECOVER => {
                        st.controller.recover();
                        sync_ui(st);
                    }
                    ID_BTN_TOGGLE_LOG => {
                        st.log_visible = !st.log_visible;
                        let cmd_show = if st.log_visible { SW_SHOW } else { SW_HIDE };
                        // SAFETY: `st.log_hwnd` is a valid child EDIT control.
                        let _ = unsafe { ShowWindow(st.log_hwnd, cmd_show) };
                        let btn_text = wide(if st.log_visible {
                            "Hide Log"
                        } else {
                            "Show Log"
                        });
                        // SAFETY: `st.toggle_log_hwnd` is a valid child BUTTON control.
                        let _ = unsafe {
                            SetWindowTextW(st.toggle_log_hwnd, PCWSTR(btn_text.as_ptr()))
                        };
                    }
                    MENU_OPEN_OTTO => {
                        sync_ui(st);
                        // SAFETY: Restores and focuses the main window on explicit tray request.
                        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
                        let _ = unsafe { SetForegroundWindow(hwnd) };
                    }
                    MENU_EXIT_OTTO => {
                        st.allow_exit = true;
                        if let Some(hotkeys) = st.hotkey_thread.take() {
                            hotkeys.shutdown();
                        }
                        let _ = st.controller.shutdown(SHUTDOWN_TIMEOUT);
                        if let Some(mut tray) = st.tray.take() {
                            tray.remove();
                        }
                        // SAFETY: Destroys our own window; triggers `WM_DESTROY` -> `PostQuitMessage`.
                        let _ = unsafe { DestroyWindow(hwnd) };
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY_EVENT => {
            if let Some(st) = window_state_mut(hwnd)
                && let Some(role) = role_from_id(wparam.0 as i32)
            {
                st.controller.handle_hotkey_event(role);
                sync_ui(st);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(st) = window_state_mut(hwnd) {
                let targets: Vec<MonitorTarget> = st.last_picked_target.iter().cloned().collect();
                st.controller
                    .handle_display_change(&WinDisplayProvider::new(), &targets);
                sync_ui(st);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if let Some(st) = window_state_mut(hwnd) {
                match wparam.0 as u32 {
                    PBT_APMSUSPEND => {
                        st.controller.handle_system_event(SystemPowerEvent::Suspend);
                        sync_ui(st);
                    }
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                        st.controller.handle_system_event(SystemPowerEvent::Resume);
                        sync_ui(st);
                    }
                    _ => {}
                }
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE => {
            if let Some(st) = window_state_mut(hwnd) {
                match wparam.0 as u32 {
                    WTS_SESSION_LOCK => {
                        st.controller
                            .handle_system_event(SystemPowerEvent::SessionLock);
                        sync_ui(st);
                    }
                    WTS_SESSION_UNLOCK => {
                        st.controller
                            .handle_system_event(SystemPowerEvent::SessionUnlock);
                        sync_ui(st);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if wparam.0 == SIZE_MINIMIZED {
                // SAFETY: Minimizing hides the window to the system tray.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let mouse_msg = (lparam.0 as u32) & 0xFFFF;
            if mouse_msg == WM_RBUTTONUP {
                let phase = window_state_mut(hwnd)
                    .map(|st| st.controller.snapshot().phase)
                    .unwrap_or(Phase::Idle);
                show_tray_menu(hwnd, phase);
            } else if mouse_msg == WM_LBUTTONUP || mouse_msg == WM_LBUTTONDBLCLK {
                if let Some(st) = window_state_mut(hwnd) {
                    sync_ui(st);
                }
                // SAFETY: Clicking the tray icon restores and focuses the main window.
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
                let _ = unsafe { SetForegroundWindow(hwnd) };
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let allow_exit = window_state_mut(hwnd).is_some_and(|st| st.allow_exit);
            if allow_exit {
                // SAFETY: Destroys our own window on explicit exit.
                let _ = unsafe { DestroyWindow(hwnd) };
            } else {
                // SAFETY: Closing hides to tray without terminating the process.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            if let Some(st) = window_state_mut(hwnd) {
                let hdc = HDC(wparam.0 as *mut _);
                let mut rect = RECT::default();
                // SAFETY: `hwnd` is valid and `rect` is a writable stack `RECT`.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let sidebar_rect = RECT {
                    left: 0,
                    top: 0,
                    right: SIDEBAR_W,
                    bottom: rect.bottom,
                };
                let divider_rect = RECT {
                    left: SIDEBAR_W,
                    top: 0,
                    right: SIDEBAR_W + 1,
                    bottom: rect.bottom,
                };
                let main_rect = RECT {
                    left: SIDEBAR_W + 1,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                };
                // SAFETY: Fills left sidebar, 1px vertical divider, and right main canvas.
                unsafe {
                    let _ = FillRect(hdc, &sidebar_rect, st.sidebar_brush);
                    let _ = FillRect(hdc, &divider_rect, st.border_brush);
                    let _ = FillRect(hdc, &main_rect, st.bg_brush);
                }
                return LRESULT(1);
            }
            // SAFETY: Delegates to default handler if state is unavailable.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CTLCOLORSTATIC => {
            if let Some(st) = window_state_mut(hwnd) {
                let hdc = HDC(wparam.0 as *mut _);
                let child = lparam.0;
                let pal = st.theme.palette();
                let is_sidebar = st.sidebar_statics.contains(&child);
                let is_muted = st.muted_statics.contains(&child);
                let fg = if is_muted {
                    pal.muted_fg_rgb
                } else {
                    pal.fg_rgb
                };
                let (bg, brush) = if is_sidebar {
                    (pal.sidebar_bg_rgb, st.sidebar_brush)
                } else {
                    (pal.bg_rgb, st.bg_brush)
                };
                // SAFETY: Sets text and background colors on the provided child DC.
                unsafe { SetTextColor(hdc, COLORREF(fg)) };
                // SAFETY: Sets background color matching sidebar or main canvas.
                unsafe { SetBkColor(hdc, COLORREF(bg)) };
                return LRESULT(brush.0 as isize);
            }
            // SAFETY: Delegates to default handler if state is unavailable.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            if let Some(st) = window_state_mut(hwnd) {
                let hdc = HDC(wparam.0 as *mut _);
                let pal = st.theme.palette();
                // SAFETY: Sets text and background colors on the provided child DC.
                unsafe { SetTextColor(hdc, COLORREF(pal.fg_rgb)) };
                // SAFETY: Sets background color matching control background.
                unsafe { SetBkColor(hdc, COLORREF(pal.control_bg_rgb)) };
                return LRESULT(st.ctrl_bg_brush.0 as isize);
            }
            // SAFETY: Delegates to default handler if state is unavailable.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            if let Some(st) = window_state_mut(hwnd) {
                if let Some(hotkeys) = st.hotkey_thread.take() {
                    hotkeys.shutdown();
                }
                let _ = st.controller.shutdown(SHUTDOWN_TIMEOUT);
                if let Some(mut tray) = st.tray.take() {
                    tray.remove();
                }
                let _ = st.session_guard.take();
                for brush in [
                    &mut st.sidebar_brush,
                    &mut st.border_brush,
                    &mut st.bg_brush,
                    &mut st.ctrl_bg_brush,
                ] {
                    if !brush.0.is_null() {
                        // SAFETY: Frees our theme brush on shutdown.
                        let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
                        *brush = HBRUSH::default();
                    }
                }
                for font in [
                    &mut st.font_regular,
                    &mut st.font_bold,
                    &mut st.font_heading,
                    &mut st.font_brand,
                ] {
                    if !font.0.is_null() {
                        // SAFETY: Frees our created Segoe UI font on shutdown.
                        let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
                        *font = HFONT::default();
                    }
                }
            }
            // SAFETY: Terminates the thread's `GetMessageW` loop cleanly.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to the default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Runs the native Win32 Otto main window and message loop until the user exits.
/// Starts strictly idle (never auto-starts automation).
pub fn run_app() -> Result<(), String> {
    let _instance_guard = match SingleInstanceGuard::acquire_default() {
        Ok(guard) => guard,
        Err(InstanceError::AlreadyRunning) => {
            let text = wide("Otto is already running. Check your system tray.");
            let title = wide("Otto");
            // SAFETY: Displays an informational modal message box with NUL-terminated UTF-16 strings.
            let _ = unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(text.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    MB_OK | MB_ICONINFORMATION,
                )
            };
            return Ok(());
        }
        Err(err) => return Err(err.to_string()),
    };

    // SAFETY: Queries the current module instance handle for window class registration.
    let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    let hinstance = HINSTANCE(hmodule.0);

    // SAFETY: Loads embedded app icon (MAKEINTRESOURCEW(1)), falling back to standard system icon.
    let icon = unsafe {
        LoadIconW(
            Some(hinstance),
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
        )
    }
    .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
    .unwrap_or_default();
    // SAFETY: Loads standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    // SAFETY: Retrieves the default system GUI font stock object.
    let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as isize;

    let class_name = wide("OttoMainWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: HBRUSH((windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut _),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `wc` is properly initialized and `class_name` is NUL-terminated UTF-16.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err("RegisterClassExW failed".to_string());
    }

    let title = wide("Otto");
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    // SAFETY: Creates the top-level main window on the UI thread.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            660,
            710,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| e.to_string())?;

    let mut controller = AppController::new_with_all_sinks(
        Box::new(WinKeyboardSink::new()),
        Box::new(WinMouseSink::new()),
        Box::new(WinKeyboardSink::new()),
        Box::new(MonotonicClock),
    );
    controller.set_wall_clock(std::sync::Arc::new(WinWallClock));
    controller.set_foreground_provider(std::sync::Arc::new(WinForegroundProvider::new()));
    controller.set_color_provider(std::sync::Arc::new(WinScreenColorProvider::new()));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    match crate::profiles::resolve_storage_location(&exe_dir, local_app_data.as_deref()) {
        Ok(loc) => controller.attach_storage(loc),
        Err(err) => controller.log_error(format!("Using in-memory settings: {err}")),
    }
    let initial_snap = controller.snapshot();

    // Row 1: Live Profile combo + CRUD + Mode combo
    create_child(
        "STATIC",
        "Profile:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        18,
        42,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let profile_cb = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        60,
        14,
        92,
        160,
        hwnd,
        ID_PROFILE_COMBO,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "New",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        156,
        13,
        36,
        24,
        hwnd,
        ID_BTN_NEW_PROF,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Rename",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        195,
        13,
        50,
        24,
        hwnd,
        ID_BTN_RENAME_PROF,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Del",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        248,
        13,
        30,
        24,
        hwnd,
        ID_BTN_DEL_PROF,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "More\u{25BE}",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        281,
        13,
        46,
        24,
        hwnd,
        ID_BTN_PROF_MORE,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Export",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        330,
        13,
        45,
        24,
        hwnd,
        ID_BTN_EXPORT,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Import",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        378,
        13,
        45,
        24,
        hwnd,
        ID_BTN_IMPORT,
        hinstance,
        font,
    );
    let mode_cb = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        428,
        14,
        132,
        160,
        hwnd,
        ID_MODE_COMBO,
        hinstance,
        font,
    );
    for m in SAMPLE_MODES {
        let s = wide(m);
        // SAFETY: `mode_cb` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                mode_cb,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Selects the first mode item.
    let _ = unsafe { SendMessageW(mode_cb, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };
    let theme_btn_hwnd = create_child(
        "BUTTON",
        ThemeMode::Light.label(),
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        566,
        13,
        62,
        24,
        hwnd,
        ID_BTN_THEME,
        hinstance,
        font,
    );

    // Row 2: Actions list box
    create_child(
        "STATIC",
        "Actions (select row to edit while Idle):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        52,
        300,
        20,
        hwnd,
        0,
        hinstance,
        font,
    );
    let btn_undo = create_child(
        "BUTTON",
        "Undo",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        416,
        48,
        44,
        23,
        hwnd,
        ID_BTN_UNDO,
        hinstance,
        font,
    );
    // SAFETY: Disabled until an undoable edit occurs.
    let _ = unsafe { EnableWindow(btn_undo, false) };
    let btn_redo = create_child(
        "BUTTON",
        "Redo",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        464,
        48,
        44,
        23,
        hwnd,
        ID_BTN_REDO,
        hinstance,
        font,
    );
    // SAFETY: Disabled until an edit is undone.
    let _ = unsafe { EnableWindow(btn_redo, false) };
    create_child(
        "BUTTON",
        "Dup",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        512,
        48,
        44,
        23,
        hwnd,
        ID_BTN_DUP_ACTION,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "\u{2191}",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        560,
        48,
        32,
        23,
        hwnd,
        ID_BTN_MOVE_UP,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "\u{2193}",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        596,
        48,
        32,
        23,
        hwnd,
        ID_BTN_MOVE_DOWN,
        hinstance,
        font,
    );
    let list_hwnd = create_child(
        "LISTBOX",
        "",
        WINDOW_STYLE(LBS_NOTIFY) | WS_BORDER | WS_VSCROLL | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        16,
        74,
        612,
        160,
        hwnd,
        ID_ACTION_LIST,
        hinstance,
        font,
    );

    // Row 3: Device selector (always visible) + right-aligned contextual action button
    create_child(
        "STATIC",
        "Type:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        248,
        34,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let type_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        52,
        244,
        96,
        120,
        hwnd,
        ID_TYPE_COMBO,
        hinstance,
        font,
    );
    for label in ["Keyboard", "Mouse", "Scroll", "Mouse Move", "Type Text"] {
        let s = wide(label);
        // SAFETY: `type_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                type_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Defaults `type_combo` to `Keyboard` (index 0).
    let _ = unsafe { SendMessageW(type_combo, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };

    create_child(
        "STATIC",
        "Name:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        158,
        248,
        40,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let action_name_edit = create_child(
        "EDIT",
        "",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        200,
        244,
        206,
        24,
        hwnd,
        ID_EDIT_ACTION_NAME,
        hinstance,
        font,
    );

    let btn_capture = create_child(
        "BUTTON",
        "Capture",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        526,
        242,
        102,
        26,
        hwnd,
        ID_BTN_CAPTURE,
        hinstance,
        font,
    );
    let btn_mouse_capture = create_child(
        "BUTTON",
        "Capture",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        418,
        242,
        100,
        26,
        hwnd,
        ID_BTN_MOUSE_CAPTURE,
        hinstance,
        font,
    );
    let btn_pick_pos = create_child(
        "BUTTON",
        "Pick Pos",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        526,
        242,
        102,
        26,
        hwnd,
        ID_BTN_PICK_POS,
        hinstance,
        font,
    );

    // Row 3b (Keyboard group — shown ONLY when Type == Keyboard)
    let kb_key_label = create_child(
        "STATIC",
        "Key:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        280,
        28,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let key_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        46,
        276,
        138,
        220,
        hwnd,
        ID_KEY_COMBO,
        hinstance,
        font,
    );
    let solo_label = wide(STANDALONE_MODIFIER_KEY_LABEL);
    // SAFETY: Adds `(Modifier only)` at index 0 of `key_combo`.
    let _ = unsafe {
        SendMessageW(
            key_combo,
            CB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(solo_label.as_ptr() as isize)),
        )
    };
    for key in Key::ALL {
        let s = wide(key.label());
        // SAFETY: `key_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                key_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    let default_key_idx = Key::ALL.iter().position(|&k| k == Key::Space).unwrap_or(0) + 1;
    // SAFETY: Selects `Space` by default (`+1` offset for `(Modifier only)` at index 0).
    let _ = unsafe {
        SendMessageW(
            key_combo,
            CB_SETCURSEL,
            Some(WPARAM(default_key_idx)),
            Some(LPARAM(0)),
        )
    };

    let make_mod_combo = |x: i32, id: usize| -> HWND {
        let cb = create_child(
            "COMBOBOX",
            "",
            WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
            WINDOW_EX_STYLE(0),
            x,
            276,
            50,
            100,
            hwnd,
            id,
            hinstance,
            font,
        );
        for opt in ["Off", "L", "R"] {
            let s = wide(opt);
            // SAFETY: `cb` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
            let _ = unsafe {
                SendMessageW(
                    cb,
                    CB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(s.as_ptr() as isize)),
                )
            };
        }
        // SAFETY: Defaults modifier dropdown to `Off` (index 0).
        let _ = unsafe { SendMessageW(cb, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };
        cb
    };

    let ctrl_label = create_child(
        "STATIC",
        "Ctrl:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        192,
        280,
        28,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let cb_ctrl = make_mod_combo(222, ID_CHK_CTRL);
    let shift_label = create_child(
        "STATIC",
        "Shift:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        280,
        280,
        32,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let cb_shift = make_mod_combo(314, ID_CHK_SHIFT);
    let alt_label = create_child(
        "STATIC",
        "Alt:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        372,
        280,
        24,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let cb_alt = make_mod_combo(398, ID_CHK_ALT);
    let win_label = create_child(
        "STATIC",
        "Win:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        456,
        280,
        28,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let cb_win = make_mod_combo(486, ID_CHK_WIN);

    // Row 3b (Mouse group — overlapping same row, shown ONLY when Type == Mouse)
    let mouse_btn_label = create_child(
        "STATIC",
        "Btn:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        280,
        28,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_btn_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        44,
        276,
        78,
        120,
        hwnd,
        ID_MOUSE_BTN_COMBO,
        hinstance,
        font,
    );
    for btn in MouseButton::ALL {
        let s = wide(btn.label());
        // SAFETY: `mouse_btn_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                mouse_btn_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Defaults `mouse_btn_combo` to `Left` (index 0).
    let _ = unsafe {
        SendMessageW(
            mouse_btn_combo,
            CB_SETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    };

    let mouse_pos_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        130,
        276,
        100,
        120,
        hwnd,
        ID_MOUSE_POS_COMBO,
        hinstance,
        font,
    );
    for mode_label in ["Current", "Fixed (X, Y)", "Relative"] {
        let s = wide(mode_label);
        // SAFETY: `mouse_pos_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                mouse_pos_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Defaults `mouse_pos_combo` to `Current` (index 0).
    let _ = unsafe {
        SendMessageW(
            mouse_pos_combo,
            CB_SETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    };

    let mouse_x_label = create_child(
        "STATIC",
        "X:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        240,
        280,
        16,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_x_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        258,
        276,
        58,
        24,
        hwnd,
        ID_EDIT_MOUSE_X,
        hinstance,
        font,
    );
    let mouse_y_label = create_child(
        "STATIC",
        "Y:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        324,
        280,
        16,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_y_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        342,
        276,
        58,
        24,
        hwnd,
        ID_EDIT_MOUSE_Y,
        hinstance,
        font,
    );
    let chk_restore_cursor = create_child(
        "BUTTON",
        "Restore",
        WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        406,
        278,
        66,
        22,
        hwnd,
        ID_CHK_RESTORE_CURSOR,
        hinstance,
        font,
    );
    let btn_restore_help = create_child(
        "BUTTON",
        "ⓘ",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        474,
        278,
        24,
        22,
        hwnd,
        ID_BTN_RESTORE_HELP,
        hinstance,
        font,
    );
    let mouse_clicks_label = create_child(
        "STATIC",
        "Clicks:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        506,
        280,
        40,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_clicks_edit = create_child(
        "EDIT",
        "1",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        548,
        276,
        36,
        24,
        hwnd,
        ID_EDIT_CLICKS,
        hinstance,
        font,
    );

    let mouse_dx_label = create_child(
        "STATIC",
        "dX (right+):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        238,
        280,
        68,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_dx_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        308,
        276,
        52,
        24,
        hwnd,
        ID_EDIT_MOUSE_DX,
        hinstance,
        font,
    );
    let mouse_dy_label = create_child(
        "STATIC",
        "dY (up+):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        368,
        280,
        70,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let mouse_dy_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        440,
        276,
        52,
        24,
        hwnd,
        ID_EDIT_MOUSE_DY,
        hinstance,
        font,
    );
    let mouse_px_label = create_child(
        "STATIC",
        "px",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        498,
        280,
        24,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );

    // Row 3b (Scroll group — overlapping same row, shown ONLY when Type == Scroll)
    let scroll_dir_label = create_child(
        "STATIC",
        "Dir:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        280,
        28,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let scroll_dir_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        46,
        276,
        88,
        120,
        hwnd,
        ID_SCROLL_DIR_COMBO,
        hinstance,
        font,
    );
    for dir_label in ["Up", "Down", "Right", "Left"] {
        let s = wide(dir_label);
        // SAFETY: `scroll_dir_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                scroll_dir_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Defaults scroll direction to `Up` (index 0).
    let _ = unsafe {
        SendMessageW(
            scroll_dir_combo,
            CB_SETCURSEL,
            Some(WPARAM(0)),
            Some(LPARAM(0)),
        )
    };
    let scroll_amount_label = create_child(
        "STATIC",
        "Amount:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        148,
        280,
        48,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let scroll_amount_edit = create_child(
        "EDIT",
        "120",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        200,
        276,
        64,
        24,
        hwnd,
        ID_EDIT_SCROLL_AMOUNT,
        hinstance,
        font,
    );
    let scroll_hint_label = create_child(
        "STATIC",
        "(120 = 1 notch)",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        274,
        280,
        120,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );

    // Row 3b (Type Text group — overlapping same row, shown ONLY when Type == Type Text)
    let text_label = create_child(
        "STATIC",
        "Text:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        280,
        34,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let text_edit = create_child(
        "EDIT",
        "",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        52,
        276,
        360,
        24,
        hwnd,
        ID_EDIT_TYPE_TEXT,
        hinstance,
        font,
    );
    let text_hint_label = create_child(
        "STATIC",
        "(never logged)",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        420,
        280,
        110,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );

    // Row 3c: When (Interval vs Before/After Action #)
    create_child(
        "STATIC",
        "When:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        318,
        38,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let when_combo = create_child(
        "COMBOBOX",
        "",
        WINDOW_STYLE(CBS_DROPDOWNLIST) | WS_TABSTOP | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        56,
        314,
        100,
        120,
        hwnd,
        ID_WHEN_COMBO,
        hinstance,
        font,
    );
    for label in ["On interval", "Before #", "After #"] {
        let s = wide(label);
        // SAFETY: `when_combo` is a valid COMBOBOX and `s` is NUL-terminated UTF-16.
        let _ = unsafe {
            SendMessageW(
                when_combo,
                CB_ADDSTRING,
                Some(WPARAM(0)),
                Some(LPARAM(s.as_ptr() as isize)),
            )
        };
    }
    // SAFETY: Defaults `when_combo` to `On interval` (index 0).
    let _ = unsafe { SendMessageW(when_combo, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };

    let trigger_target_label = create_child(
        "STATIC",
        "#",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        166,
        318,
        14,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let trigger_target_edit = create_child(
        "EDIT",
        "1",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        182,
        314,
        42,
        24,
        hwnd,
        ID_EDIT_TRIGGER_TARGET,
        hinstance,
        font,
    );
    let trigger_delay_label = create_child(
        "STATIC",
        "Delay (ms):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        236,
        318,
        72,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let trigger_delay_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        310,
        314,
        64,
        24,
        hwnd,
        ID_EDIT_TRIGGER_DELAY,
        hinstance,
        font,
    );

    // Row 4: Interval (H / M / S / MS) + Hold + CRUD buttons
    let interval_label = create_child(
        "STATIC",
        "Interval:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        354,
        48,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let interval_h_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        66,
        350,
        34,
        24,
        hwnd,
        ID_EDIT_INTERVAL_H,
        hinstance,
        font,
    );
    let interval_h_unit = create_child(
        "STATIC",
        "h",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        103,
        354,
        12,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let interval_m_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        118,
        350,
        34,
        24,
        hwnd,
        ID_EDIT_INTERVAL_M,
        hinstance,
        font,
    );
    let interval_m_unit = create_child(
        "STATIC",
        "m",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        155,
        354,
        14,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let interval_s_edit = create_child(
        "EDIT",
        "10",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        172,
        350,
        36,
        24,
        hwnd,
        ID_EDIT_INTERVAL_S,
        hinstance,
        font,
    );
    let interval_s_unit = create_child(
        "STATIC",
        "s",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        211,
        354,
        12,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let interval_ms_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        226,
        350,
        42,
        24,
        hwnd,
        ID_EDIT_INTERVAL_MS,
        hinstance,
        font,
    );
    let interval_ms_unit = create_child(
        "STATIC",
        "ms",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        271,
        354,
        22,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    create_child(
        "STATIC",
        "Hold (s):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        300,
        354,
        50,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let hold_edit = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        352,
        350,
        42,
        24,
        hwnd,
        ID_EDIT_HOLD,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Add",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        400,
        348,
        40,
        26,
        hwnd,
        ID_BTN_ADD,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Update",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        444,
        348,
        48,
        26,
        hwnd,
        ID_BTN_UPDATE,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Remove",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        496,
        348,
        52,
        26,
        hwnd,
        ID_BTN_REMOVE,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "On/Off",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        552,
        348,
        46,
        26,
        hwnd,
        ID_BTN_TOGGLE_ACTION,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Test",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        602,
        348,
        40,
        26,
        hwnd,
        ID_BTN_TEST_ACTION,
        hinstance,
        font,
    );

    // Row 4b: Run options strip (countdown, limits, immediate-first)
    create_child(
        "STATIC",
        "Countdown (s):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        388,
        82,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let edit_countdown = create_child(
        "EDIT",
        "0",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        100,
        384,
        40,
        24,
        hwnd,
        ID_EDIT_COUNTDOWN,
        hinstance,
        font,
    );
    create_child(
        "STATIC",
        "Max runs:",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        148,
        388,
        56,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let edit_max_runs = create_child(
        "EDIT",
        "",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        206,
        384,
        46,
        24,
        hwnd,
        ID_EDIT_MAX_RUNS,
        hinstance,
        font,
    );
    create_child(
        "STATIC",
        "Max dur (s):",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        260,
        388,
        68,
        22,
        hwnd,
        0,
        hinstance,
        font,
    );
    let edit_max_dur = create_child(
        "EDIT",
        "",
        WS_BORDER | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        330,
        384,
        46,
        24,
        hwnd,
        ID_EDIT_MAX_DUR,
        hinstance,
        font,
    );
    let chk_immediate_first = create_child(
        "BUTTON",
        "Immediate first",
        WINDOW_STYLE(BS_AUTOCHECKBOX as u32) | WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        386,
        386,
        120,
        22,
        hwnd,
        ID_CHK_IMMEDIATE_FIRST,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Color",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        554,
        384,
        74,
        24,
        hwnd,
        ID_BTN_PIXEL_COND,
        hinstance,
        font,
    );

    // Row 5: Run controls + Recover + Hotkeys + Target App + accessible status label
    let btn_start = create_child(
        "BUTTON",
        "Start/Pause (F8)",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        16,
        426,
        104,
        28,
        hwnd,
        ID_BTN_START,
        hinstance,
        font,
    );
    let btn_stop = create_child(
        "BUTTON",
        "Stop (F9)",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        124,
        426,
        68,
        28,
        hwnd,
        ID_BTN_STOP,
        hinstance,
        font,
    );
    let toggle_log_hwnd = create_child(
        "BUTTON",
        "Hide Log",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        196,
        426,
        58,
        28,
        hwnd,
        ID_BTN_TOGGLE_LOG,
        hinstance,
        font,
    );
    let btn_recover = create_child(
        "BUTTON",
        "Recover",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        258,
        426,
        52,
        28,
        hwnd,
        ID_BTN_RECOVER,
        hinstance,
        font,
    );
    // SAFETY: Disabled until `Phase::Faulted` occurs.
    let _ = unsafe { EnableWindow(btn_recover, false) };
    create_child(
        "BUTTON",
        "Hotkeys",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        314,
        426,
        54,
        28,
        hwnd,
        ID_BTN_HOTKEYS,
        hinstance,
        font,
    );
    create_child(
        "BUTTON",
        "Target App",
        WS_TABSTOP,
        WINDOW_EX_STYLE(0),
        372,
        426,
        68,
        28,
        hwnd,
        ID_BTN_TARGET_APP,
        hinstance,
        font,
    );
    let status_hwnd = create_child(
        "STATIC",
        &initial_snap.status_text,
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        446,
        432,
        182,
        24,
        hwnd,
        ID_STATUS_LABEL,
        hinstance,
        font,
    );

    // Row 6: Activity log + low-overhead stats bar (updated only inside `sync_ui`)
    let log_hwnd = create_child(
        "EDIT",
        "",
        WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32) | WS_BORDER | WS_VSCROLL,
        WINDOW_EX_STYLE(0),
        16,
        466,
        612,
        168,
        hwnd,
        ID_LOG_EDIT,
        hinstance,
        font,
    );
    let stats_hwnd = create_child(
        "STATIC",
        &initial_snap.stats.format_summary(),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        639,
        612,
        20,
        hwnd,
        ID_STATS_LABEL,
        hinstance,
        font,
    );

    let tray = TrayIcon::add(hwnd, 1, icon, "Otto").ok();
    let session_guard = match SessionNotificationGuard::register(hwnd) {
        Ok(guard) => Some(guard),
        Err(err) => {
            controller.log_error(format!(
                "Session-lock auto-stop unavailable (WTSRegisterSessionNotification failed: {err})."
            ));
            None
        }
    };

    let hotkey_thread = match spawn_hotkey_thread(
        hwnd,
        HotkeyBinding::default_bindings(),
        controller.control(),
    ) {
        Ok(handle) => {
            controller.set_emergency_stop_available(true, None);
            Some(handle)
        }
        Err(err) => {
            controller.set_emergency_stop_available(false, Some(err));
            None
        }
    };

    let pal = ThemeMode::Dark.palette();
    // SAFETY: Creates initial solid Dark-first theme brushes.
    let sidebar_brush = unsafe { CreateSolidBrush(COLORREF(pal.sidebar_bg_rgb)) };
    // SAFETY: Creates initial 1px divider border brush.
    let border_brush = unsafe { CreateSolidBrush(COLORREF(pal.border_rgb)) };
    // SAFETY: Creates initial main canvas background brush.
    let bg_brush = unsafe { CreateSolidBrush(COLORREF(pal.bg_rgb)) };
    // SAFETY: Creates initial control background brush.
    let ctrl_bg_brush = unsafe { CreateSolidBrush(COLORREF(pal.control_bg_rgb)) };

    let segoe = wide("Segoe UI");
    let make_font = |height: i32, weight: i32| -> HFONT {
        // SAFETY: Creates a ClearType `Segoe UI` GDI font freed in `WM_DESTROY`.
        unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(segoe.as_ptr()),
            )
        }
    };
    let font_regular = make_font(-13, 400);
    let font_bold = make_font(-12, 700);
    let font_heading = make_font(-20, 600);
    let font_brand = make_font(-22, 700);

    // Transform all previously created single-column controls into the 2-column grid
    // (Left sidebar: 0..220, Right main canvas: 240..940).
    let mut existing = Vec::new();
    // SAFETY: Walks direct child windows of `hwnd` using `GW_CHILD` / `GW_HWNDNEXT`.
    if let Ok(mut cur) = unsafe { GetWindow(hwnd, GW_CHILD) } {
        while !cur.0.is_null() {
            existing.push(cur);
            match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
                Ok(next) => cur = next,
                Err(_) => break,
            }
        }
    }
    for child in existing {
        // SAFETY: Applies clean `Segoe UI` regular font to every existing control.
        let _ = unsafe {
            SendMessageW(
                child,
                WM_SETFONT,
                Some(WPARAM(font_regular.0 as usize)),
                Some(LPARAM(1)),
            )
        };
        let mut wr = RECT::default();
        // SAFETY: Reads child window bounds in screen coordinates and converts to client coords.
        if unsafe { GetWindowRect(child, &mut wr) }.is_err() {
            continue;
        }
        let mut tl = windows::Win32::Foundation::POINT {
            x: wr.left,
            y: wr.top,
        };
        let mut br = windows::Win32::Foundation::POINT {
            x: wr.right,
            y: wr.bottom,
        };
        // SAFETY: Converts screen points to `hwnd` client coordinates.
        unsafe {
            let _ = ScreenToClient(hwnd, &mut tl);
            let _ = ScreenToClient(hwnd, &mut br);
        }
        let (x, y, w, h) = (tl.x, tl.y, br.x - tl.x, br.y - tl.y);
        if y < 44 {
            // Hide legacy crowded top-bar buttons (all accessible in sidebar `More▾`).
            // SAFETY: Hides legacy control handle.
            let _ = unsafe { ShowWindow(child, SW_HIDE) };
        } else if y < 72 {
            // Actions header row: shift right onto main canvas.
            let nx = if x > 350 { x + 312 } else { CANVAS_X };
            // SAFETY: Moves control to new 2-column coordinate.
            let _ = unsafe { MoveWindow(child, nx, y + 30, w, h, false) };
        } else if (238..378).contains(&y) {
            // Action editor rows: shift cleanly onto main canvas.
            // SAFETY: Moves control to new 2-column coordinate.
            let _ = unsafe { MoveWindow(child, x + 224, y + 38, w, h, false) };
        } else if (378..418).contains(&y) {
            // Run options strip.
            // SAFETY: Moves control to new 2-column coordinate.
            let _ = unsafe { MoveWindow(child, x + 224, y + 48, w, h, false) };
        }
    }

    // Resize main window to spacious 2-column workspace (`976 x 720` outer).
    // SAFETY: Resizes main window cleanly before first `ShowWindow`.
    let _ = unsafe { MoveWindow(hwnd, 80, 60, 976, 720, false) };

    // Left Sidebar controls (`x = 16..204`).
    let brand_title_hwnd = create_child(
        "STATIC",
        "OTTO",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        14,
        188,
        26,
        hwnd,
        0,
        hinstance,
        font_brand.0 as isize,
    );
    let brand_sub_hwnd = create_child(
        "STATIC",
        "Desktop automation",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        40,
        188,
        18,
        hwnd,
        0,
        hinstance,
        font_regular.0 as isize,
    );
    let profiles_hdr_hwnd = create_child(
        "STATIC",
        "PROFILES",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        74,
        188,
        18,
        hwnd,
        0,
        hinstance,
        font_bold.0 as isize,
    );
    // Position existing live `profile_cb` prominently inside the sidebar.
    // SAFETY: Moves and shows live profile selector in sidebar.
    unsafe {
        let _ = MoveWindow(profile_cb, 16, 96, 188, 220, false);
        let _ = ShowWindow(profile_cb, SW_SHOW);
        if let Ok(b_new) = GetDlgItem(Some(hwnd), ID_BTN_NEW_PROF as i32) {
            let _ = SetWindowTextW(b_new, PCWSTR(wide("+ New").as_ptr()));
            let _ = MoveWindow(b_new, 16, 130, 90, 26, false);
            let _ = ShowWindow(b_new, SW_SHOW);
        }
        if let Ok(b_more) = GetDlgItem(Some(hwnd), ID_BTN_PROF_MORE as i32) {
            let _ = SetWindowTextW(b_more, PCWSTR(wide("More\u{25BE}").as_ptr()));
            let _ = MoveWindow(b_more, 114, 130, 90, 26, false);
            let _ = ShowWindow(b_more, SW_SHOW);
        }
    }

    let guards_hdr_hwnd = create_child(
        "STATIC",
        "ACTIVE GUARDS",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        182,
        188,
        18,
        hwnd,
        0,
        hinstance,
        font_bold.0 as isize,
    );
    let guard_target_label = create_child(
        "STATIC",
        &format_target_app_badge(controller.target_rule()),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        206,
        188,
        32,
        hwnd,
        0,
        hinstance,
        font_regular.0 as isize,
    );
    let guard_pixel_label = create_child(
        "STATIC",
        &format_pixel_condition_badge(controller.pixel_condition()),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        282,
        188,
        32,
        hwnd,
        0,
        hinstance,
        font_regular.0 as isize,
    );
    let guard_hotkey_label = create_child(
        "STATIC",
        &format!(
            "{} / {}",
            controller.hotkey_label(ControlHotkeyRole::Toggle),
            controller.hotkey_label(ControlHotkeyRole::EmergencyStop)
        ),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        16,
        358,
        188,
        20,
        hwnd,
        0,
        hinstance,
        font_regular.0 as isize,
    );

    // Move Guard action buttons + Theme toggle into the sidebar cleanly.
    // SAFETY: Moves existing guard/theme buttons into the left sidebar.
    unsafe {
        if let Ok(b) = GetDlgItem(Some(hwnd), ID_BTN_TARGET_APP as i32) {
            let _ = MoveWindow(b, 16, 242, 188, 26, false);
            let _ = ShowWindow(b, SW_SHOW);
        }
        if let Ok(b) = GetDlgItem(Some(hwnd), ID_BTN_PIXEL_COND as i32) {
            let _ = SetWindowTextW(b, PCWSTR(wide("Pixel Color").as_ptr()));
            let _ = MoveWindow(b, 16, 318, 188, 26, false);
            let _ = ShowWindow(b, SW_SHOW);
        }
        if let Ok(b) = GetDlgItem(Some(hwnd), ID_BTN_HOTKEYS as i32) {
            let _ = MoveWindow(b, 16, 384, 188, 26, false);
            let _ = ShowWindow(b, SW_SHOW);
        }
        let _ = MoveWindow(theme_btn_hwnd, 16, 634, 188, 28, false);
        let _ = ShowWindow(theme_btn_hwnd, SW_SHOW);
    }

    // Right Main Canvas Top Bar (`x = 240..940`).
    let profile_heading_hwnd = create_child(
        "STATIC",
        &controller.profiles().active_profile().name,
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        CANVAS_X,
        14,
        230,
        28,
        hwnd,
        0,
        hinstance,
        font_heading.0 as isize,
    );
    // SAFETY: Positions top bar controls, action list, footer stats, and activity log cleanly.
    unsafe {
        let _ = MoveWindow(status_hwnd, CANVAS_X, 44, 240, 20, false);
        let _ = MoveWindow(mode_cb, 492, 18, 130, 160, false);
        let _ = ShowWindow(mode_cb, SW_SHOW);
        let _ = MoveWindow(btn_start, 634, 16, 128, 32, false);
        let _ = MoveWindow(btn_stop, 768, 16, 92, 32, false);
        let _ = MoveWindow(btn_recover, 866, 16, 74, 32, false);
        let _ = MoveWindow(list_hwnd, CANVAS_X, 102, 700, 164, false);
        let _ = MoveWindow(stats_hwnd, CANVAS_X, 476, 600, 20, false);
        let _ = MoveWindow(toggle_log_hwnd, 856, 472, 84, 24, false);
        let _ = MoveWindow(log_hwnd, CANVAS_X, 502, 700, 160, false);
    }

    let sidebar_statics = vec![
        brand_title_hwnd.0 as isize,
        brand_sub_hwnd.0 as isize,
        profiles_hdr_hwnd.0 as isize,
        guards_hdr_hwnd.0 as isize,
        guard_target_label.0 as isize,
        guard_pixel_label.0 as isize,
        guard_hotkey_label.0 as isize,
    ];
    let muted_statics = vec![
        brand_sub_hwnd.0 as isize,
        profiles_hdr_hwnd.0 as isize,
        guards_hdr_hwnd.0 as isize,
        guard_target_label.0 as isize,
        guard_pixel_label.0 as isize,
        guard_hotkey_label.0 as isize,
        stats_hwnd.0 as isize,
    ];

    let mut state = Box::new(AppWindowState {
        controller,
        main_hwnd: hwnd,
        profile_cb,
        mode_cb,
        list_hwnd,
        type_combo,
        action_name_edit,
        kb_key_label,
        key_combo,
        ctrl_label,
        cb_ctrl,
        shift_label,
        cb_shift,
        alt_label,
        cb_alt,
        win_label,
        cb_win,
        btn_capture,
        mouse_btn_label,
        mouse_btn_combo,
        mouse_clicks_label,
        mouse_clicks_edit,
        mouse_pos_combo,
        mouse_x_label,
        mouse_x_edit,
        mouse_y_label,
        mouse_y_edit,
        chk_restore_cursor,
        btn_restore_help,
        mouse_dx_label,
        mouse_dx_edit,
        mouse_dy_label,
        mouse_dy_edit,
        mouse_px_label,
        btn_mouse_capture,
        btn_pick_pos,
        scroll_dir_label,
        scroll_dir_combo,
        scroll_amount_label,
        scroll_amount_edit,
        scroll_hint_label,
        text_label,
        text_edit,
        text_hint_label,
        when_combo,
        trigger_target_label,
        trigger_target_edit,
        trigger_delay_label,
        trigger_delay_edit,
        interval_label,
        interval_h_edit,
        interval_h_unit,
        interval_m_edit,
        interval_m_unit,
        interval_s_edit,
        interval_s_unit,
        interval_ms_edit,
        interval_ms_unit,
        hold_edit,
        edit_countdown,
        edit_max_runs,
        edit_max_dur,
        chk_immediate_first,
        status_hwnd,
        log_hwnd,
        toggle_log_hwnd,
        btn_recover,
        btn_undo,
        btn_redo,
        btn_start,
        btn_stop,
        stats_hwnd,
        theme_btn_hwnd,
        profile_heading_hwnd,
        guard_target_label,
        guard_pixel_label,
        guard_hotkey_label,
        sidebar_statics,
        muted_statics,
        font_regular,
        font_bold,
        font_heading,
        font_brand,
        log_visible: true,
        allow_exit: false,
        last_actions: Vec::new(),
        last_profiles: Vec::new(),
        last_phase: None,
        last_picked_target: None,
        theme: ThemeMode::Dark,
        sidebar_brush,
        border_brush,
        bg_brush,
        ctrl_bg_brush,
        tray,
        hotkey_thread,
        session_guard,
    });
    sync_editor_visibility(&state);
    sync_ui(&mut state);

    // SAFETY: Stores pointer to `state` (which outlives the entire message loop below) in
    // `hwnd`'s `GWLP_USERDATA` slot.
    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&mut *state as *mut AppWindowState) as isize,
        );
    }

    // SAFETY: Shows and paints the initial main window.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };

    let mut msg = MSG::default();
    loop {
        // SAFETY: Message-driven loop; blocks until a message arrives (zero polling).
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
        if ret <= 0 {
            break;
        }
        // SAFETY: Standard Win32 message translation and dispatch.
        let _ = unsafe { TranslateMessage(&msg) };
        unsafe { DispatchMessageW(&msg) };
    }

    // SAFETY: Clears `GWLP_USERDATA` before `state` drops at end of function.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    Ok(())
}
