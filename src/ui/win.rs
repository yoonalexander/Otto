//! Native Win32 main window (`windows` crate only).
//!
//! Uses `GWLP_USERDATA` (`SetWindowLongPtrW` / `GetWindowLongPtrW`) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â zero `static mut`.
//! Strictly message-driven (`GetMessageW` / `TranslateMessage` / `DispatchMessageW`):
//! zero `SetTimer` polling and zero continuous repaint. All `unsafe` Win32 calls live in
//! this module with `// SAFETY:` comments.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC,
    DeleteObject, EndPaint, FF_DONTCARE, GdiFlush, GetMonitorInfoW, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW,
    RedrawWindow, SRCCOPY, ScreenToClient, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
    VK_RETURN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    BS_OWNERDRAW, BeginDeferWindowPos, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DeferWindowPos, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
    EndDeferWindowPos, GWLP_USERDATA, GetClientRect, GetCursorPos, GetDlgItem, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HDWP, HMENU, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW,
    IDC_CROSS, IDI_APPLICATION, IsWindowVisible, IsZoomed, KillTimer, LWA_ALPHA, LoadCursorW,
    LoadIconW, MB_ICONINFORMATION, MB_OK, MINMAXINFO, MSG, MessageBoxW, NCCALCSIZE_PARAMS,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PostMessageW, PostQuitMessage,
    RegisterClassExW, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
    SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DISPLAYCHANGE, WM_DRAWITEM,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOVE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT,
    WM_POWERBROADCAST, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFONT, WM_SETREDRAW, WM_SIZE,
    WM_SYSKEYDOWN, WM_TIMER, WM_WTSSESSION_CHANGE, WM_XBUTTONDOWN, WNDCLASSEXW, WS_CAPTION,
    WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_OVERLAPPED, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE,
    WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::PCWSTR;

use crate::app::{
    ActionTrigger, AppController, DEFAULT_CLICK_SPACING, EditableAction, EditableActionKind,
    LocalDateTime, MousePosMode, RunMode, STANDALONE_MODIFIER_KEY_LABEL, SystemPowerEvent,
    WallClock, duration_to_hmsms, parse_action_fields_with_modifiers, parse_clicks_str,
    parse_execution_options, parse_interval_hmsms, parse_mouse_action_fields_with_mode,
    parse_mouse_drag_action_fields, parse_schedule_plan_fields_ext, parse_scroll_action_fields,
    parse_sequence_repeat_fields, parse_trigger_fields, parse_type_text_action_fields,
};
use crate::automation::control::Phase;
use crate::display::win::WinDisplayProvider;
use crate::display::{
    ColorMatchMode, DisplayProvider, FocusLossPolicy, MonitorTarget, PickerOutcome, PixelCondition,
    RgbColor, ScreenColorProvider, TargetWindowRule, WinForegroundProvider, WinScreenColorProvider,
    confirm_pick,
};
use crate::hotkeys::backend::{
    HotkeyEvent, hotkey_id, profile_hotkey_id, profile_index_from_id, role_from_id,
};
use crate::hotkeys::conflict::{ControlHotkeyRole, HotkeyBinding, HotkeyModifiers};
use crate::hotkeys::win::HotkeyThreadHandle;
use crate::input::key::{Key, Modifier};
use crate::input::mouse::{MouseButton, MousePosition};
use crate::input::win::WinKeyboardSink;
use crate::input::win::mouse::{WinMouseSink, query_cursor_pos, query_virtual_desktop_bounds};
use crate::profiles::{AppSettings, StorageMode};
use crate::scheduler::clock::MonotonicClock;
use crate::scheduler::schedule::{ScheduleRecurrence, format_weekday_mask};
use crate::scheduler::sequence::SequenceRepeat;
use crate::tray::{
    MENU_EXIT_OTTO, MENU_OPEN_OTTO, MENU_PAUSE, MENU_START, MENU_STOP, TrayIcon, WM_TRAY_ICON,
    format_tray_tooltip, profile_index_from_menu_id, show_tray_menu,
};

use super::capture::{CaptureResult, evaluate_capture_key};
use super::draw::{
    ACTIVITY_HDR_H, ButtonVariant, CAPTION_BTN_GAP, CAPTION_BTN_H, CAPTION_BTN_W, CaptionIcon,
    DrawItemStruct, GdiPlusGuard, ODT_BUTTON, ODT_STATIC, PANE_HDR_H, RunningIndicatorOverlay,
    SIDEBAR_W, SS_OWNERDRAW, TITLEBAR_H, TITLEBAR_RIGHT_CLUSTER_W, ThemeFadeOverlay, TooltipPopup,
    WM_TOOLTIP_HOVER, WM_TOOLTIP_LEAVE, WorkspaceMetrics, apply_dwm_dark_mode,
    draw_caption_icon_button, draw_chip_toggle, draw_dropdown_field, draw_gear_icon_button,
    draw_owner_button, draw_rounded_box, draw_status_indicator, draw_theme_icon_button,
    draw_toggle_switch, fill_solid_rect, install_button_hover, install_dialog_edit_keys,
    install_no_erase, is_button_hovered, paint_edit_well, paint_workspace_chrome,
    set_dwm_dark_mode,
};
use super::dropdown::{DropdownRegistry, WM_DROPDOWN_CLOSED, WM_DROPDOWN_PICK};
use super::instance::{InstanceError, SingleInstanceGuard};
use super::menu::{MenuItem, show_context_menu};
use super::model::{
    SAMPLE_MODES, ThemeMode, ThemePalette, format_pixel_condition_badge, format_target_app_badge,
    rgb,
};
use super::scroll::{
    ListKind, WM_LIST_RCLICK, WM_LIST_REORDER, WM_LIST_SELCHANGE, create_custom_list,
    create_custom_log, get_list_selected, set_list_items, set_list_reorderable, set_list_selected,
    set_list_theme, set_log_text, set_log_theme,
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
const MENU_PROF_HOTKEY: usize = 3005;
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
const ID_BTN_TOGGLE_SIDEBAR: usize = 1096;
const ID_BTN_CAPTION_MIN: usize = 1097;
const ID_BTN_CAPTION_MAX: usize = 1098;
const ID_BTN_CAPTION_CLOSE: usize = 1099;
const ID_SEQ_REPEAT_COMBO: usize = 1100;
const ID_SEQ_COUNT_EDIT: usize = 1101;
const ID_SEQ_APPLY: usize = 1102;
const ID_SCHED_REC_COMBO: usize = 1103;
const ID_SCHED_TIME_EDIT: usize = 1104;
const ID_SCHED_DATE_EDIT: usize = 1105;
const ID_SCHED_APPLY: usize = 1106;
const ID_EDIT_DRAG_END_X: usize = 1107;
const ID_EDIT_DRAG_END_Y: usize = 1108;
const ID_EDIT_DRAG_DUR: usize = 1109;
const ID_KEY_MODE_COMBO: usize = 1110;
const ID_BTN_SETTINGS: usize = 1111;
const ID_SET_THEME_COMBO: usize = 1112;
const ID_SET_TRAY_CHK: usize = 1113;
const ID_SET_HOTKEYS_BTN: usize = 1114;
const ID_SET_SAVE: usize = 1115;
const ID_SET_CLOSE: usize = 1116;
const ID_TGT_STOP_ON_CLOSE: usize = 1117;
const ID_PHK_KEY: usize = 1118;
const ID_PHK_CTRL: usize = 1119;
const ID_PHK_SHIFT: usize = 1120;
const ID_PHK_ALT: usize = 1121;
const ID_PHK_WIN: usize = 1122;
const ID_PHK_CLEAR: usize = 1123;
const ID_PHK_CANCEL: usize = 1124;
const ID_PHK_SAVE: usize = 1125;
const ID_SCHED_DAYS_EDIT: usize = 1126;
const ID_SET_KEEP_AWAKE_CHK: usize = 1127;
const ID_SET_INDICATOR_CHK: usize = 1128;
const ID_SET_OPEN_FOLDER: usize = 1129;
const ID_SET_EXPORT_ALL: usize = 1130;
const ID_SET_IMPORT_ALL: usize = 1131;

/// RAII wrapper around `SetThreadExecutionState` ensuring Otto never leaves a
/// keep-awake assertion active after Pause, Stop, Fault, Exit, or setting disable.
struct KeepAwakeGuard {
    active: bool,
}

impl KeepAwakeGuard {
    const fn new() -> Self {
        Self { active: false }
    }

    fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        if active {
            // SAFETY: Plain Win32 flag call requesting system stay awake while running.
            let _ = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        } else {
            // SAFETY: Clears the calling thread's execution-state requirement cleanly.
            let _ = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
        self.active = active;
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        self.set_active(false);
    }
}

const BN_CLICKED: u32 = 0;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const EN_CHANGE: u32 = 0x0300;
const SIZE_MINIMIZED: usize = 1;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const TIMER_SIDEBAR_ANIM: usize = 1;
const TIMER_TOGGLE_ANIM: usize = 2;
const TIMER_THEME_FADE: usize = 3;
const SIDEBAR_ANIM_SECS: f32 = 0.22;
const TOGGLE_ANIM_SECS: f32 = 0.11;

struct AppWindowState {
    controller: AppController,
    main_hwnd: HWND,
    profile_cb: HWND,
    list_hwnd: HWND,
    action_name_edit: HWND,
    kb_key_label: HWND,
    key_combo: HWND,
    key_mode_label: HWND,
    key_mode_btn: HWND,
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
    drag_end_x_label: HWND,
    drag_end_x_edit: HWND,
    drag_end_y_label: HWND,
    drag_end_y_edit: HWND,
    drag_dur_label: HWND,
    drag_dur_edit: HWND,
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
    btn_dup: HWND,
    btn_up: HWND,
    btn_down: HWND,
    btn_remove: HWND,
    btn_add: HWND,
    btn_update: HWND,
    btn_toggle_action: HWND,
    btn_test_action: HWND,
    btn_start: HWND,
    btn_stop: HWND,
    mode_btn: HWND,
    mode_hint_hwnd: HWND,
    seq_repeat_label: HWND,
    seq_repeat_btn: HWND,
    seq_count_label: HWND,
    seq_count_edit: HWND,
    seq_apply_btn: HWND,
    sched_rec_label: HWND,
    sched_rec_btn: HWND,
    sched_time_label: HWND,
    sched_time_edit: HWND,
    sched_date_label: HWND,
    sched_date_edit: HWND,
    sched_days_label: HWND,
    sched_days_edit: HWND,
    sched_apply_btn: HWND,
    type_btn: HWND,
    when_btn: HWND,
    btn_new_prof: HWND,
    btn_prof_more: HWND,
    btn_target_app: HWND,
    btn_pixel_cond: HWND,
    btn_hotkeys: HWND,
    btn_toggle_sidebar: HWND,
    btn_cap_min: HWND,
    btn_cap_max: HWND,
    btn_cap_close: HWND,
    breadcrumb_hwnd: HWND,
    profiles_hdr_hwnd: HWND,
    guards_hdr_hwnd: HWND,
    actions_hdr_hwnd: HWND,
    inspector_hdr_hwnd: HWND,
    activity_hdr_hwnd: HWND,
    type_label_hwnd: HWND,
    name_label_hwnd: HWND,
    when_label_hwnd: HWND,
    hold_label_hwnd: HWND,
    countdown_label_hwnd: HWND,
    max_runs_label_hwnd: HWND,
    max_dur_label_hwnd: HWND,
    stats_hwnd: HWND,
    theme_btn_hwnd: HWND,
    btn_settings: HWND,
    guard_target_label: HWND,
    guard_pixel_label: HWND,
    guard_hotkey_label: HWND,
    sidebar_statics: Vec<isize>,
    panel_statics: Vec<isize>,
    muted_statics: Vec<isize>,
    edit_hwnds: Vec<HWND>,
    focused_edit: Option<HWND>,
    dropdowns: DropdownRegistry,
    tooltip: TooltipPopup,
    theme_fade: ThemeFadeOverlay,
    running_indicator: RunningIndicatorOverlay,
    restore_cursor_checked: bool,
    immediate_first_checked: bool,
    restore_knob_t: f32,
    restore_knob_from: f32,
    restore_anim_start: Option<Instant>,
    immediate_knob_t: f32,
    immediate_knob_from: f32,
    immediate_anim_start: Option<Instant>,
    sidebar_open: bool,
    sidebar_cur_w: i32,
    sidebar_anim_from: i32,
    sidebar_anim_to: i32,
    sidebar_anim_start: Option<Instant>,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_small: HFONT,
    font_mono: HFONT,
    log_visible: bool,
    allow_exit: bool,
    last_actions: Vec<String>,
    last_profiles: Vec<String>,
    pending_hotkey_profile_id: Option<crate::profiles::ProfileId>,
    last_phase: Option<Phase>,
    last_picked_target: Option<MonitorTarget>,
    last_synced_mode: Option<RunMode>,
    theme: ThemeMode,
    sidebar_brush: HBRUSH,
    card_brush: HBRUSH,
    border_brush: HBRUSH,
    bg_brush: HBRUSH,
    ctrl_bg_brush: HBRUSH,
    tray: Option<TrayIcon>,
    hotkey_thread: Option<HotkeyThreadHandle>,
    session_guard: Option<SessionNotificationGuard>,
    keep_awake: KeepAwakeGuard,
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

fn selected_list_index(hwnd: HWND) -> Option<usize> {
    get_list_selected(hwnd)
}

fn sync_editor_visibility(st: &AppWindowState) {
    let type_sel = st.dropdowns.selected(ID_TYPE_COMBO);
    let is_kb = type_sel == 0;
    let is_mouse = type_sel == 1;
    let is_scroll = type_sel == 2;
    let is_move = type_sel == 3;
    let is_text = type_sel == 4;
    let is_drag = type_sel == 5;
    let is_pos_mode = is_mouse || is_move;
    let kb_show = if is_kb { SW_SHOW } else { SW_HIDE };
    let mouse_btn_show = if is_mouse || is_drag {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let mouse_only_show = if is_mouse { SW_SHOW } else { SW_HIDE };
    let pos_show = if is_pos_mode { SW_SHOW } else { SW_HIDE };
    let scroll_show = if is_scroll { SW_SHOW } else { SW_HIDE };
    let text_show = if is_text { SW_SHOW } else { SW_HIDE };
    let drag_show = if is_drag { SW_SHOW } else { SW_HIDE };

    for hwnd in [
        st.kb_key_label,
        st.key_combo,
        st.key_mode_label,
        st.key_mode_btn,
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
    let hold_enabled = !(is_kb && st.dropdowns.selected(ID_KEY_MODE_COMBO) != 0);
    // SAFETY: Disables `hold_edit` when `Key mode` is `Down` or `Up`.
    let _ = unsafe { EnableWindow(st.hold_edit, hold_enabled) };
    for hwnd in [st.mouse_btn_label, st.mouse_btn_combo, st.btn_mouse_capture] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, mouse_btn_show) };
    }
    for hwnd in [st.mouse_clicks_label, st.mouse_clicks_edit] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, mouse_only_show) };
    }
    for hwnd in [
        st.drag_end_x_label,
        st.drag_end_x_edit,
        st.drag_end_y_label,
        st.drag_end_y_edit,
        st.drag_dur_label,
        st.drag_dur_edit,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(hwnd, drag_show) };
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

    let pos_sel = st.dropdowns.selected(ID_MOUSE_POS_COMBO);
    let fixed_show = if (is_pos_mode && pos_sel == 1) || is_drag {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let rel_show = if is_pos_mode && pos_sel == 2 {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let restore_show = if (is_mouse && pos_sel == 1) || is_drag {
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

    let when_sel = st.dropdowns.selected(ID_WHEN_COMBO);
    let is_interval = when_sel == 0;
    let is_chain = when_sel == 1 || when_sel == 2;
    let is_after_elapsed = when_sel == 5;
    let interval_show = if is_interval || is_after_elapsed {
        SW_SHOW
    } else {
        SW_HIDE
    };
    let trigger_show = if is_chain { SW_SHOW } else { SW_HIDE };

    let int_lbl_text = if is_after_elapsed {
        "After"
    } else if st.controller.mode() == RunMode::Sequence {
        "Delay before"
    } else {
        "Interval"
    };
    let int_lbl_w = wide(int_lbl_text);
    // SAFETY: `st.interval_label` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(st.interval_label, PCWSTR(int_lbl_w.as_ptr())) };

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
    // Light nor Dark mode leaves visual artifacts or stale edit wells.
    let _ = unsafe { InvalidateRect(Some(st.main_hwnd), None, true) };
}

fn parse_editor(st: &AppWindowState) -> Result<EditableAction, String> {
    let mode_idx = st.dropdowns.selected(ID_WHEN_COMBO);
    let trigger = match mode_idx {
        3 => ActionTrigger::OnStart,
        4 => ActionTrigger::OnCompletion,
        5 => {
            let elapsed = parse_interval_hmsms(
                &get_edit_text(st.interval_h_edit),
                &get_edit_text(st.interval_m_edit),
                &get_edit_text(st.interval_s_edit),
                &get_edit_text(st.interval_ms_edit),
            )?;
            let elapsed_ms = elapsed.as_millis() as u64;
            if elapsed_ms == 0 || elapsed_ms > crate::automation::engine::MAX_AFTER_ELAPSED_MS {
                return Err(format!(
                    "Elapsed delay must be between 1 ms and 24 hours ({} ms).",
                    crate::automation::engine::MAX_AFTER_ELAPSED_MS
                ));
            }
            ActionTrigger::AfterElapsed { elapsed_ms }
        }
        _ => parse_trigger_fields(
            mode_idx,
            &get_edit_text(st.trigger_target_edit),
            &get_edit_text(st.trigger_delay_edit),
        )?,
    };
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
    let type_sel = st.dropdowns.selected(ID_TYPE_COMBO);
    if type_sel == 1 {
        let btn_sel = st.dropdowns.selected(ID_MOUSE_BTN_COMBO);
        let btn_label = MouseButton::ALL.get(btn_sel).map_or("", |b| b.label());
        let pos_sel = st.dropdowns.selected(ID_MOUSE_POS_COMBO);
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
            st.restore_cursor_checked,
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
        let pos_sel = st.dropdowns.selected(ID_MOUSE_POS_COMBO);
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

    if type_sel == 5 {
        let btn_sel = st.dropdowns.selected(ID_MOUSE_BTN_COMBO);
        let btn_label = MouseButton::ALL
            .get(btn_sel)
            .copied()
            .unwrap_or(MouseButton::Left)
            .label();
        let mut action = parse_mouse_drag_action_fields(
            btn_label,
            &get_edit_text(st.mouse_x_edit),
            &get_edit_text(st.mouse_y_edit),
            &get_edit_text(st.drag_end_x_edit),
            &get_edit_text(st.drag_end_y_edit),
            &get_edit_text(st.drag_dur_edit),
            st.restore_cursor_checked,
            parsed_interval,
            trigger,
        )?;
        action.interval = interval;
        return Ok(action);
    }

    if type_sel == 2 {
        let dir_idx = st.dropdowns.selected(ID_SCROLL_DIR_COMBO);
        let mut action = parse_scroll_action_fields(
            dir_idx,
            &get_edit_text(st.scroll_amount_edit),
            parsed_interval,
            trigger,
        )?;
        action.interval = interval;
        return Ok(action);
    }

    let sel = st.dropdowns.selected(ID_KEY_COMBO);
    let key_label = if sel == 0 {
        STANDALONE_MODIFIER_KEY_LABEL
    } else if sel - 1 < Key::ALL.len() {
        Key::ALL[sel - 1].label()
    } else {
        ""
    };
    let mut modifiers = Vec::new();
    for (id, left, right) in [
        (ID_CHK_CTRL, Modifier::LeftCtrl, Modifier::RightCtrl),
        (ID_CHK_SHIFT, Modifier::LeftShift, Modifier::RightShift),
        (ID_CHK_ALT, Modifier::LeftAlt, Modifier::RightAlt),
        (ID_CHK_WIN, Modifier::LeftWin, Modifier::RightWin),
    ] {
        match st.dropdowns.selected(id) {
            1 => modifiers.push(left),
            2 => modifiers.push(right),
            _ => {}
        }
    }
    let key_mode = st.dropdowns.selected(ID_KEY_MODE_COMBO);
    let hold_str = if key_mode == 0 {
        get_edit_text(st.hold_edit)
    } else {
        "0".to_string()
    };
    let mut action =
        parse_action_fields_with_modifiers(key_label, &modifiers, parsed_interval, &hold_str)?;
    if let EditableActionKind::Keyboard { chord } = action.kind {
        action.kind = match key_mode {
            1 => EditableActionKind::KeyDown { chord },
            2 => EditableActionKind::KeyUp { chord },
            _ => EditableActionKind::Keyboard { chord },
        };
    }
    action.interval = interval;
    Ok(action.with_trigger(trigger))
}

fn set_mod_dropdown(dropdowns: &mut DropdownRegistry, id: usize, has_left: bool, has_right: bool) {
    let idx = if has_left {
        1
    } else if has_right {
        2
    } else {
        0
    };
    dropdowns.set_selected(id, idx);
}

fn load_action_into_editor(st: &mut AppWindowState, index: usize) {
    let Some(item) = st.controller.actions().get(index).cloned() else {
        return;
    };
    let name_w = wide(item.name.as_deref().unwrap_or(""));
    // SAFETY: `st.action_name_edit` is a valid EDIT control and `name_w` is NUL-terminated UTF-16.
    let _ = unsafe { SetWindowTextW(st.action_name_edit, PCWSTR(name_w.as_ptr())) };
    match item.kind {
        EditableActionKind::Keyboard { chord }
        | EditableActionKind::KeyDown { chord }
        | EditableActionKind::KeyUp { chord } => {
            let mode_idx = match item.kind {
                EditableActionKind::KeyDown { .. } => 1,
                EditableActionKind::KeyUp { .. } => 2,
                _ => 0,
            };
            st.dropdowns.set_selected(ID_KEY_MODE_COMBO, mode_idx);
            st.dropdowns.set_selected(ID_TYPE_COMBO, 0);
            if let Some(standalone) = chord.standalone_modifier() {
                st.dropdowns.set_selected(ID_KEY_COMBO, 0);
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_CTRL,
                    standalone == Modifier::LeftCtrl,
                    standalone == Modifier::RightCtrl,
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_SHIFT,
                    standalone == Modifier::LeftShift,
                    standalone == Modifier::RightShift,
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_ALT,
                    standalone == Modifier::LeftAlt,
                    standalone == Modifier::RightAlt,
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_WIN,
                    standalone == Modifier::LeftWin,
                    standalone == Modifier::RightWin,
                );
            } else {
                if let Some(primary) = chord.primary_key()
                    && let Some(pos) = Key::ALL.iter().position(|&k| k == primary)
                {
                    st.dropdowns.set_selected(ID_KEY_COMBO, pos + 1);
                }
                let mods = chord.modifiers();
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_CTRL,
                    mods.contains(Modifier::LeftCtrl),
                    mods.contains(Modifier::RightCtrl),
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_SHIFT,
                    mods.contains(Modifier::LeftShift),
                    mods.contains(Modifier::RightShift),
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_ALT,
                    mods.contains(Modifier::LeftAlt),
                    mods.contains(Modifier::RightAlt),
                );
                set_mod_dropdown(
                    &mut st.dropdowns,
                    ID_CHK_WIN,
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
            st.dropdowns.set_selected(ID_TYPE_COMBO, 1);
            let cs = wide(&clicks.to_string());
            // SAFETY: `st.mouse_clicks_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.mouse_clicks_edit, PCWSTR(cs.as_ptr())) };
            if let Some(pos) = MouseButton::ALL.iter().position(|&b| b == button) {
                st.dropdowns.set_selected(ID_MOUSE_BTN_COMBO, pos);
            }
            match position {
                MousePosition::Current => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 0);
                }
                MousePosition::Fixed { x, y } => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 1);
                    let xs = wide(&x.to_string());
                    let ys = wide(&y.to_string());
                    // SAFETY: `mouse_x_edit` and `mouse_y_edit` are valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_x_edit, PCWSTR(xs.as_ptr())) };
                    // SAFETY: `mouse_y_edit` is a valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_y_edit, PCWSTR(ys.as_ptr())) };
                }
                MousePosition::Relative { dx, dy } => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 2);
                    let dxs = wide(&dx.to_string());
                    // Convert stored screen-space dy (down+) back to UI Cartesian Y (up+).
                    let dys = wide(&dy.saturating_neg().to_string());
                    // SAFETY: `mouse_dx_edit` and `mouse_dy_edit` are valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_dx_edit, PCWSTR(dxs.as_ptr())) };
                    // SAFETY: `mouse_dy_edit` is a valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_dy_edit, PCWSTR(dys.as_ptr())) };
                }
            }
            st.restore_cursor_checked = restore_cursor;
            st.restore_knob_t = if restore_cursor { 1.0 } else { 0.0 };
            st.restore_anim_start = None;
            // SAFETY: Repaints toggle switch cleanly.
            let _ = unsafe { InvalidateRect(Some(st.chk_restore_cursor), None, false) };
        }
        EditableActionKind::MouseMove { position } => {
            st.dropdowns.set_selected(ID_TYPE_COMBO, 3);
            match position {
                MousePosition::Current => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 0);
                }
                MousePosition::Fixed { x, y } => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 1);
                    let xs = wide(&x.to_string());
                    let ys = wide(&y.to_string());
                    // SAFETY: Valid EDIT controls.
                    let _ = unsafe { SetWindowTextW(st.mouse_x_edit, PCWSTR(xs.as_ptr())) };
                    // SAFETY: Valid EDIT control.
                    let _ = unsafe { SetWindowTextW(st.mouse_y_edit, PCWSTR(ys.as_ptr())) };
                }
                MousePosition::Relative { dx, dy } => {
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 2);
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
            st.dropdowns.set_selected(ID_TYPE_COMBO, 4);
            let ws = wide(text);
            // SAFETY: `st.text_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.text_edit, PCWSTR(ws.as_ptr())) };
        }
        EditableActionKind::MouseDrag {
            button,
            start,
            end,
            duration_ms,
            restore_cursor,
            ..
        } => {
            st.dropdowns.set_selected(ID_TYPE_COMBO, 5);
            let btn_idx = MouseButton::ALL
                .iter()
                .position(|&b| b == button)
                .unwrap_or(0);
            st.dropdowns.set_selected(ID_MOUSE_BTN_COMBO, btn_idx);
            let (sx, sy) = match start {
                MousePosition::Fixed { x, y } => (x, y),
                MousePosition::Relative { dx, dy } => (dx, dy),
                MousePosition::Current => (0, 0),
            };
            let (ex, ey) = match end {
                MousePosition::Fixed { x, y } => (x, y),
                MousePosition::Relative { dx, dy } => (dx, dy),
                MousePosition::Current => (sx, sy),
            };
            for (ed, val) in [
                (st.mouse_x_edit, sx.to_string()),
                (st.mouse_y_edit, sy.to_string()),
                (st.drag_end_x_edit, ex.to_string()),
                (st.drag_end_y_edit, ey.to_string()),
                (st.drag_dur_edit, duration_ms.to_string()),
            ] {
                let w = wide(&val);
                // SAFETY: Valid EDIT control.
                let _ = unsafe { SetWindowTextW(ed, PCWSTR(w.as_ptr())) };
            }
            st.restore_cursor_checked = restore_cursor;
            st.restore_knob_t = if restore_cursor { 1.0 } else { 0.0 };
            st.restore_knob_from = st.restore_knob_t;
            st.restore_anim_start = None;
            // SAFETY: Repaints toggle switch cleanly.
            let _ = unsafe { InvalidateRect(Some(st.chk_restore_cursor), None, false) };
        }
        EditableActionKind::Scroll { vertical, delta } => {
            st.dropdowns.set_selected(ID_TYPE_COMBO, 2);
            let dir_idx = match (vertical, delta >= 0) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            st.dropdowns.set_selected(ID_SCROLL_DIR_COMBO, dir_idx);
            let amt = wide(&delta.unsigned_abs().to_string());
            // SAFETY: `st.scroll_amount_edit` is a valid EDIT control.
            let _ = unsafe { SetWindowTextW(st.scroll_amount_edit, PCWSTR(amt.as_ptr())) };
        }
    }
    match item.trigger {
        ActionTrigger::Interval | ActionTrigger::Broken { .. } => {
            st.dropdowns.set_selected(ID_WHEN_COMBO, 0);
        }
        ActionTrigger::OnStart => {
            st.dropdowns.set_selected(ID_WHEN_COMBO, 3);
        }
        ActionTrigger::OnCompletion => {
            st.dropdowns.set_selected(ID_WHEN_COMBO, 4);
        }
        ActionTrigger::AfterElapsed { elapsed_ms } => {
            st.dropdowns.set_selected(ID_WHEN_COMBO, 5);
            let (h, m, s, ms) = duration_to_hmsms(Duration::from_millis(elapsed_ms));
            for (ed, val) in [
                (st.interval_h_edit, h),
                (st.interval_m_edit, m),
                (st.interval_s_edit, s),
                (st.interval_ms_edit, ms),
            ] {
                let w = wide(&val.to_string());
                // SAFETY: Valid EDIT control.
                let _ = unsafe { SetWindowTextW(ed, PCWSTR(w.as_ptr())) };
            }
        }
        ActionTrigger::Before {
            target_index,
            delay,
        } => {
            st.dropdowns.set_selected(ID_WHEN_COMBO, 1);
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
            st.dropdowns.set_selected(ID_WHEN_COMBO, 2);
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
    // SAFETY: `st.status_hwnd` is a valid owner-drawn STATIC control and `status` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(st.status_hwnd, PCWSTR(status.as_ptr())) };
    // SAFETY: Repaints the flat status indicator immediately.
    let _ = unsafe { InvalidateRect(Some(st.status_hwnd), None, false) };
    set_log_text(st.log_hwnd, &st.controller.log_text());
}

fn sync_mode_strip(st: &AppWindowState) {
    let mode = st.controller.mode();
    let (hint, interval_lbl) = match mode {
        RunMode::Interval => (
            "Each enabled action repeats independently on its own timer.",
            "Interval",
        ),
        RunMode::Sequence => (
            "Runs enabled actions in order, one after another.",
            "Delay before",
        ),
        RunMode::Scheduled => ("Runs actions at the scheduled local time.", "Interval"),
    };
    let hint_w = wide(hint);
    // SAFETY: `st.mode_hint_hwnd` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(st.mode_hint_hwnd, PCWSTR(hint_w.as_ptr())) };
    let int_w = wide(interval_lbl);
    // SAFETY: `st.interval_label` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(st.interval_label, PCWSTR(int_w.as_ptr())) };

    let is_seq = mode == RunMode::Sequence;
    let is_seq_count = is_seq && st.dropdowns.selected(ID_SEQ_REPEAT_COMBO) == 2;
    let seq_show = if is_seq { SW_SHOWNOACTIVATE } else { SW_HIDE };
    let seq_cnt_show = if is_seq_count {
        SW_SHOWNOACTIVATE
    } else {
        SW_HIDE
    };
    for h in [st.seq_repeat_label, st.seq_repeat_btn, st.seq_apply_btn] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(h, seq_show) };
    }
    for h in [st.seq_count_label, st.seq_count_edit] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(h, seq_cnt_show) };
    }

    let is_sched = mode == RunMode::Scheduled;
    let sched_rec = st.dropdowns.selected(ID_SCHED_REC_COMBO);
    let is_sched_once = is_sched && sched_rec == 2;
    let is_sched_custom = is_sched && sched_rec == 3;
    let sched_show = if is_sched { SW_SHOWNOACTIVATE } else { SW_HIDE };
    let sched_date_show = if is_sched_once {
        SW_SHOWNOACTIVATE
    } else {
        SW_HIDE
    };
    let sched_days_show = if is_sched_custom {
        SW_SHOWNOACTIVATE
    } else {
        SW_HIDE
    };
    for h in [
        st.sched_rec_label,
        st.sched_rec_btn,
        st.sched_time_label,
        st.sched_time_edit,
        st.sched_apply_btn,
    ] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(h, sched_show) };
    }
    for h in [st.sched_date_label, st.sched_date_edit] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(h, sched_date_show) };
    }
    for h in [st.sched_days_label, st.sched_days_edit] {
        // SAFETY: Valid child control handle belonging to the main window.
        let _ = unsafe { ShowWindow(h, sched_days_show) };
    }
}

fn sync_mode_controls_from_controller(st: &mut AppWindowState) {
    let mode = st.controller.mode();
    let mode_idx = match mode {
        RunMode::Interval => 0,
        RunMode::Sequence => 1,
        RunMode::Scheduled => 2,
    };
    st.dropdowns.set_selected(ID_MODE_COMBO, mode_idx);

    match st.controller.sequence_repeat() {
        SequenceRepeat::Infinite => st.dropdowns.set_selected(ID_SEQ_REPEAT_COMBO, 0),
        SequenceRepeat::Once => st.dropdowns.set_selected(ID_SEQ_REPEAT_COMBO, 1),
        SequenceRepeat::Count(n) => {
            st.dropdowns.set_selected(ID_SEQ_REPEAT_COMBO, 2);
            let txt = wide(&n.to_string());
            // SAFETY: Valid EDIT child control.
            let _ = unsafe { SetWindowTextW(st.seq_count_edit, PCWSTR(txt.as_ptr())) };
        }
    }

    let plan = st.controller.schedule_plan().clone();
    let (rec_idx, h, m, s, date_opt, days_opt) = match plan.recurrence {
        ScheduleRecurrence::Daily {
            hour,
            minute,
            second,
        } => (0, hour, minute, second, None, None),
        ScheduleRecurrence::Weekdays {
            hour,
            minute,
            second,
        } => (1, hour, minute, second, None, None),
        ScheduleRecurrence::Once { at } => (
            2,
            at.hour,
            at.minute,
            at.second,
            Some((at.year, at.month, at.day)),
            None,
        ),
        ScheduleRecurrence::CustomDays {
            hour,
            minute,
            second,
            weekday_mask,
        } => (3, hour, minute, second, None, Some(weekday_mask)),
    };
    st.dropdowns.set_selected(ID_SCHED_REC_COMBO, rec_idx);
    let mut time_parts = vec![format!("{h:02}:{m:02}:{s:02}")];
    for &(eh, em, es) in &plan.extra_times {
        time_parts.push(format!("{eh:02}:{em:02}:{es:02}"));
    }
    let time_w = wide(&time_parts.join(", "));
    // SAFETY: Valid EDIT child control.
    let _ = unsafe { SetWindowTextW(st.sched_time_edit, PCWSTR(time_w.as_ptr())) };
    if let Some((y, mo, d)) = date_opt {
        let date_w = wide(&format!("{y:04}-{mo:02}-{d:02}"));
        // SAFETY: Valid EDIT child control.
        let _ = unsafe { SetWindowTextW(st.sched_date_edit, PCWSTR(date_w.as_ptr())) };
    }
    if let Some(mask) = days_opt {
        let days_w = wide(&format_weekday_mask(mask));
        // SAFETY: Valid EDIT child control.
        let _ = unsafe { SetWindowTextW(st.sched_days_edit, PCWSTR(days_w.as_ptr())) };
    }
    st.last_synced_mode = Some(mode);
    sync_mode_strip(st);
}

fn sync_running_indicator(state: &mut AppWindowState) {
    let phase = state.controller.snapshot().phase;
    let enabled = state.controller.settings().show_running_indicator;
    if enabled && matches!(phase, Phase::Running | Phase::Paused) {
        let stop_hk = state
            .controller
            .hotkey_label(ControlHotkeyRole::EmergencyStop);
        state
            .running_indicator
            .show(phase, &stop_hk, state.theme.palette(), state.font_semibold);
    } else {
        state.running_indicator.hide();
    }
}

fn sync_ui(state: &mut AppWindowState) {
    let profile_names: Vec<String> = state
        .controller
        .profiles()
        .profiles
        .iter()
        .map(|p| {
            let mut label = p.name.clone();
            if let Some(app_tag) = p
                .target_rule
                .as_ref()
                .filter(|r| !r.is_unrestricted())
                .and_then(|r| {
                    r.process_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            r.title_contains
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                })
            {
                label.push_str(&format!(" \u{00B7} {app_tag}"));
            }
            if let Some(hk) = p.hotkey {
                label.push_str(&format!("  [{hk}]"));
            }
            label
        })
        .collect();
    if state.last_profiles != profile_names {
        set_list_items(state.profile_cb, profile_names.clone());
        state.last_profiles = profile_names;
    }
    if let Some(active_pos) = state
        .controller
        .profiles()
        .profiles
        .iter()
        .position(|p| p.id == state.controller.profiles().active_profile_id)
    {
        set_list_selected(state.profile_cb, Some(active_pos));
    }

    let snap = state.controller.snapshot();
    let mode_now = state.controller.mode();
    let display_actions: Vec<String> = match mode_now {
        RunMode::Sequence => snap
            .actions
            .iter()
            .map(|row| {
                row.replace("(every ", "(delay ")
                    .replace(", every ", ", delay ")
            })
            .collect(),
        _ => snap.actions.clone(),
    };
    if state.last_actions != display_actions {
        let prev_sel = selected_list_index(state.list_hwnd);
        set_list_items(state.list_hwnd, display_actions.clone());
        let next_sel = prev_sel
            .filter(|&s| s < display_actions.len())
            .or_else(|| (!display_actions.is_empty()).then_some(0));
        set_list_selected(state.list_hwnd, next_sel);
        state.last_actions = display_actions;
    }

    let actions_hdr = wide(&format!("Actions  ({})", state.last_actions.len()));
    // SAFETY: Updates Actions pane header count.
    let _ = unsafe { SetWindowTextW(state.actions_hdr_hwnd, PCWSTR(actions_hdr.as_ptr())) };

    let status = wide(&snap.status_text);
    // SAFETY: `state.status_hwnd` is a valid owner-drawn STATIC control and `status` is NUL-terminated.
    let _ = unsafe { SetWindowTextW(state.status_hwnd, PCWSTR(status.as_ptr())) };
    // SAFETY: Repaints the flat status indicator.
    let _ = unsafe { InvalidateRect(Some(state.status_hwnd), None, false) };

    state.keep_awake.set_active(
        state.controller.settings().keep_awake_while_running && snap.phase == Phase::Running,
    );
    sync_running_indicator(state);
    if state.last_phase != Some(snap.phase) {
        if let Some(ref mut tray) = state.tray {
            tray.update_tooltip(format_tray_tooltip(snap.phase));
        }
        let show_recover = if snap.phase == Phase::Faulted {
            SW_SHOW
        } else {
            SW_HIDE
        };
        // SAFETY: Shows and enables Recover button only while Faulted.
        unsafe {
            let _ = EnableWindow(state.btn_recover, snap.phase == Phase::Faulted);
            let _ = ShowWindow(state.btn_recover, show_recover);
        }
        state.last_phase = Some(snap.phase);
    }
    // SAFETY: Valid child BUTTON controls; enabled only while Idle with available history.
    let _ = unsafe { EnableWindow(state.btn_undo, snap.phase == Phase::Idle && snap.can_undo) };
    // SAFETY: Valid child BUTTON control; enabled only while Idle with available redo history.
    let _ = unsafe { EnableWindow(state.btn_redo, snap.phase == Phase::Idle && snap.can_redo) };

    let hk_toggle = state.controller.hotkey_label(ControlHotkeyRole::Toggle);
    let start_caption = match snap.phase {
        Phase::Running => format!("\u{23F8} Pause  {hk_toggle}"),
        Phase::Paused => format!("\u{25B6} Resume  {hk_toggle}"),
        _ => format!("\u{25B6} Start  {hk_toggle}"),
    };
    let start_label = wide(&start_caption);
    // SAFETY: `state.btn_start` is a valid BUTTON control.
    let _ = unsafe { SetWindowTextW(state.btn_start, PCWSTR(start_label.as_ptr())) };
    let _ = unsafe { InvalidateRect(Some(state.btn_start), None, false) };

    let stop_label = wide("\u{25A1} Stop");
    // SAFETY: `state.btn_stop` is a valid BUTTON control.
    let _ = unsafe { SetWindowTextW(state.btn_stop, PCWSTR(stop_label.as_ptr())) };

    set_log_text(state.log_hwnd, &state.controller.log_text());

    let stats_text = wide(&snap.stats.format_summary());
    // SAFETY: `state.stats_hwnd` is a valid STATIC control.
    let _ = unsafe { SetWindowTextW(state.stats_hwnd, PCWSTR(stats_text.as_ptr())) };

    let crumb = wide(&format!(
        "Profiles / {}",
        state.controller.profiles().active_profile().name
    ));
    // SAFETY: Updates integrated title bar breadcrumb.
    let _ = unsafe { SetWindowTextW(state.breadcrumb_hwnd, PCWSTR(crumb.as_ptr())) };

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
    if state.last_synced_mode != Some(state.controller.mode()) {
        sync_mode_controls_from_controller(state);
    } else {
        sync_mode_strip(state);
    }
    // SAFETY: Repaints the compact live Pixel Color swatch in the sidebar.
    let _ = unsafe { InvalidateRect(Some(state.main_hwnd), None, true) };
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
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | style,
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
                                st.dropdowns.set_selected(ID_KEY_COMBO, pos + 1);
                            }
                            set_mod_dropdown(&mut st.dropdowns, ID_CHK_CTRL, ctrl, false);
                            set_mod_dropdown(&mut st.dropdowns, ID_CHK_SHIFT, shift, false);
                            set_mod_dropdown(&mut st.dropdowns, ID_CHK_ALT, alt, false);
                            set_mod_dropdown(&mut st.dropdowns, ID_CHK_WIN, win, false);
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

    let title = wide("Press a key or chordÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ (Esc to cancel)");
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
                st.dropdowns.set_selected(ID_MOUSE_BTN_COMBO, pos);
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

    let title = wide("Press a mouse buttonÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ (Esc to cancel)");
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
                    st.dropdowns.set_selected(ID_TYPE_COMBO, 1);
                    st.dropdowns.set_selected(ID_MOUSE_POS_COMBO, 1);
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

/// Shared Antigravity-styled chrome state for Otto's secondary modal dialogs
/// (Hotkeys, Pixel Color, Target App, Rename Profile).
struct DialogChrome {
    owner: HWND,
    pal: ThemePalette,
    bg_brush: HBRUSH,
    control_brush: HBRUSH,
    font_reg: HFONT,
    font_semi: HFONT,
    edit_hwnds: Vec<HWND>,
    focused_edit: Option<HWND>,
    primary_ids: Vec<usize>,
    secondary_ids: Vec<usize>,
    ghost_ids: Vec<usize>,
    bold_statics: Vec<isize>,
    toggle_states: Vec<(usize, bool)>,
    dropdowns: DropdownRegistry,
    footer_y: i32,
    swatch_rect: Option<RECT>,
    confirm_id: usize,
    cancel_id: usize,
}

impl Drop for DialogChrome {
    fn drop(&mut self) {
        // SAFETY: Deletes GDI brushes created exclusively for this dialog instance.
        unsafe {
            if !self.bg_brush.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.bg_brush.0));
            }
            if !self.control_brush.0.is_null() {
                let _ = DeleteObject(HGDIOBJ(self.control_brush.0));
            }
        }
    }
}

impl DialogChrome {
    #[allow(clippy::too_many_arguments)]
    fn add_label(
        &mut self,
        dlg: HWND,
        hinstance: HINSTANCE,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        bold: bool,
    ) -> HWND {
        let font = if bold {
            self.font_semi.0 as isize
        } else {
            self.font_reg.0 as isize
        };
        let lbl = create_child(
            "STATIC",
            text,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            x,
            y,
            w,
            h,
            dlg,
            0,
            hinstance,
            font,
        );
        if bold {
            self.bold_statics.push(lbl.0 as isize);
        }
        lbl
    }

    #[allow(clippy::too_many_arguments)]
    fn add_edit(
        &mut self,
        dlg: HWND,
        hinstance: HINSTANCE,
        text: &str,
        id: usize,
        x: i32,
        y: i32,
        w: i32,
    ) -> HWND {
        let edit = create_child(
            "EDIT",
            text,
            WINDOW_STYLE(ES_AUTOHSCROLL as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            x,
            y,
            w,
            18,
            dlg,
            id,
            hinstance,
            self.font_reg.0 as isize,
        );
        install_dialog_edit_keys(edit, self.confirm_id, self.cancel_id);
        self.edit_hwnds.push(edit);
        edit
    }

    #[allow(clippy::too_many_arguments)]
    fn add_dropdown(
        &mut self,
        dlg: HWND,
        hinstance: HINSTANCE,
        id: usize,
        items: Vec<String>,
        selected: usize,
        x: i32,
        y: i32,
        w: i32,
    ) -> HWND {
        let btn = create_child(
            "BUTTON",
            "",
            WINDOW_STYLE(BS_OWNERDRAW as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            x,
            y,
            w,
            26,
            dlg,
            id,
            hinstance,
            self.font_reg.0 as isize,
        );
        install_button_hover(btn);
        self.dropdowns.register(id, btn, items, selected);
        btn
    }

    #[allow(clippy::too_many_arguments)]
    fn add_chip(
        &mut self,
        dlg: HWND,
        hinstance: HINSTANCE,
        text: &str,
        id: usize,
        active: bool,
        x: i32,
        y: i32,
        w: i32,
    ) -> HWND {
        let btn = create_child(
            "BUTTON",
            text,
            WINDOW_STYLE(BS_OWNERDRAW as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            x,
            y,
            w,
            24,
            dlg,
            id,
            hinstance,
            self.font_reg.0 as isize,
        );
        install_button_hover(btn);
        self.toggle_states.push((id, active));
        btn
    }

    #[allow(clippy::too_many_arguments)]
    fn add_button(
        &mut self,
        dlg: HWND,
        hinstance: HINSTANCE,
        text: &str,
        id: usize,
        variant: ButtonVariant,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> HWND {
        let font = if variant == ButtonVariant::Primary {
            self.font_semi.0 as isize
        } else {
            self.font_reg.0 as isize
        };
        let btn = create_child(
            "BUTTON",
            text,
            WINDOW_STYLE(BS_OWNERDRAW as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            x,
            y,
            w,
            h,
            dlg,
            id,
            hinstance,
            font,
        );
        install_button_hover(btn);
        match variant {
            ButtonVariant::Primary => self.primary_ids.push(id),
            ButtonVariant::Ghost => self.ghost_ids.push(id),
            _ => self.secondary_ids.push(id),
        }
        btn
    }

    fn is_toggle_on(&self, id: usize) -> bool {
        self.toggle_states
            .iter()
            .find(|&&(tid, _)| tid == id)
            .is_some_and(|&(_, on)| on)
    }

    fn flip_toggle(&mut self, id: usize) -> bool {
        if let Some((_, on)) = self.toggle_states.iter_mut().find(|(tid, _)| *tid == id) {
            *on = !*on;
            true
        } else {
            false
        }
    }

    fn button_variant(&self, id: usize) -> ButtonVariant {
        if self.primary_ids.contains(&id) {
            ButtonVariant::Primary
        } else if self.ghost_ids.contains(&id) {
            ButtonVariant::Ghost
        } else {
            ButtonVariant::Secondary
        }
    }
}

fn dialog_chrome_mut<'a>(dlg: HWND) -> Option<&'a mut DialogChrome> {
    // SAFETY: Reads `DialogChrome` pointer stored in dialog's `GWLP_USERDATA`.
    let raw = unsafe { GetWindowLongPtrW(dlg, GWLP_USERDATA) };
    if raw == 0 {
        None
    } else {
        // SAFETY: Valid heap `Box<DialogChrome>` owned by `dlg` until `WM_NCDESTROY`.
        Some(unsafe { &mut *(raw as *mut DialogChrome) })
    }
}

#[allow(clippy::too_many_arguments)]
fn create_styled_dialog(
    owner: HWND,
    class_name_str: &str,
    title_str: &str,
    width: i32,
    height: i32,
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    footer_y: i32,
    swatch_rect: Option<RECT>,
    confirm_id: usize,
    cancel_id: usize,
) -> Option<(HWND, HINSTANCE)> {
    // SAFETY: Queries current module instance handle.
    let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
    let hinstance = HINSTANCE(hmodule.0);

    let (theme, font_reg, font_semi) = if let Some(st) = window_state_mut(owner) {
        (st.theme, st.font_regular, st.font_semibold)
    } else {
        (ThemeMode::Dark, HFONT::default(), HFONT::default())
    };
    let pal = theme.palette();

    let class_name = wide(class_name_str);
    // SAFETY: Loads standard arrow cursor for dialog class.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if class is already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    // Center dialog over owner window cleanly.
    let mut owner_rc = RECT::default();
    // SAFETY: `owner` is a valid parent window handle and `owner_rc` is a writable stack `RECT`.
    let (x, y) = if unsafe { GetWindowRect(owner, &mut owner_rc) }.is_ok() {
        let cx = owner_rc.left + ((owner_rc.right - owner_rc.left) - width) / 2;
        let cy = owner_rc.top + ((owner_rc.bottom - owner_rc.top) - height) / 2;
        (cx.max(24), cy.max(24))
    } else {
        (CW_USEDEFAULT, CW_USEDEFAULT)
    };

    let title = wide(title_str);
    // SAFETY: Creates hidden owned dialog so DWM dark mode & theme brushes apply before first show.
    let dlg = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }
    .ok()?;

    apply_dwm_dark_mode(dlg, theme == ThemeMode::Dark);

    // SAFETY: Creates solid brushes for dialog surface and borderless EDIT controls; freed in `Drop`.
    let (bg_brush, control_brush) = unsafe {
        (
            CreateSolidBrush(COLORREF(pal.bg_rgb)),
            CreateSolidBrush(COLORREF(pal.control_bg_rgb)),
        )
    };
    let chrome = Box::new(DialogChrome {
        owner,
        pal,
        bg_brush,
        control_brush,
        font_reg,
        font_semi,
        edit_hwnds: Vec::new(),
        focused_edit: None,
        primary_ids: Vec::new(),
        secondary_ids: Vec::new(),
        ghost_ids: Vec::new(),
        bold_statics: Vec::new(),
        toggle_states: Vec::new(),
        dropdowns: DropdownRegistry::default(),
        footer_y,
        swatch_rect,
        confirm_id,
        cancel_id,
    });
    // SAFETY: Stores heap `DialogChrome` pointer in `dlg`'s `GWLP_USERDATA`; freed on `WM_NCDESTROY`.
    unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, Box::into_raw(chrome) as isize) };

    Some((dlg, hinstance))
}

fn finalize_styled_dialog(dlg: HWND, initial_focus: Option<HWND>) {
    // SAFETY: Shows dialog cleanly with atomic repaint (zero white flash) and sets initial focus.
    unsafe {
        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = RedrawWindow(
            Some(dlg),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
        let _ = SetForegroundWindow(dlg);
        if let Some(focus) = initial_focus {
            let _ = SetFocus(Some(focus));
        }
    }
}

/// Handles all shared Antigravity chrome messages for secondary modal dialogs.
/// Returns `Some(LRESULT)` when fully handled, or `None` to let the dialog's own logic proceed.
fn handle_dialog_chrome_msg(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match msg {
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Double-buffered GDI/GDI+ paint over `hwnd`'s client area.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rc = RECT::default();
            // SAFETY: Queries client rect of valid dialog HWND.
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                // SAFETY: Paints full dialog into memory DC and blits atomically to `hdc`.
                unsafe {
                    let mem_dc = CreateCompatibleDC(Some(hdc));
                    let bmp = CreateCompatibleBitmap(hdc, w, h);
                    let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));

                    fill_solid_rect(mem_dc, rc, chrome.pal.bg_rgb);
                    if chrome.footer_y > 0 {
                        fill_solid_rect(
                            mem_dc,
                            RECT {
                                left: 0,
                                top: chrome.footer_y,
                                right: w,
                                bottom: chrome.footer_y + 1,
                            },
                            chrome.pal.border_rgb,
                        );
                    }
                    for &edit in &chrome.edit_hwnds {
                        if !IsWindowVisible(edit).as_bool() {
                            continue;
                        }
                        let mut wr = RECT::default();
                        if GetWindowRect(edit, &mut wr).is_ok() {
                            let mut tl = POINT {
                                x: wr.left,
                                y: wr.top,
                            };
                            let mut br = POINT {
                                x: wr.right,
                                y: wr.bottom,
                            };
                            let _ = ScreenToClient(hwnd, &mut tl);
                            let _ = ScreenToClient(hwnd, &mut br);
                            paint_edit_well(
                                mem_dc,
                                RECT {
                                    left: tl.x,
                                    top: tl.y,
                                    right: br.x,
                                    bottom: br.y,
                                },
                                &chrome.pal,
                                chrome.focused_edit == Some(edit),
                            );
                        }
                    }
                    if let Some(swatch_rc) = chrome.swatch_rect {
                        let hex_str = GetDlgItem(Some(hwnd), ID_PX_HEX_EDIT as i32)
                            .map(get_edit_text)
                            .unwrap_or_default();
                        match RgbColor::from_hex(&hex_str) {
                            Ok(c) => draw_rounded_box(
                                mem_dc,
                                swatch_rc,
                                6.0,
                                rgb(c.r, c.g, c.b),
                                Some(chrome.pal.control_border_rgb),
                            ),
                            Err(_) => draw_rounded_box(
                                mem_dc,
                                swatch_rc,
                                6.0,
                                chrome.pal.control_bg_rgb,
                                Some(chrome.pal.danger_border_rgb),
                            ),
                        }
                    }

                    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
                    let _ = SelectObject(mem_dc, old_bmp);
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                    let _ = DeleteDC(mem_dc);
                }
            }
            // SAFETY: Ends paint cycle started by `BeginPaint`.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            Some(LRESULT(0))
        }
        WM_CTLCOLORSTATIC => {
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                let hdc = HDC(wparam.0 as *mut _);
                let ctrl = lparam.0;
                let fg = if chrome.bold_statics.contains(&ctrl) {
                    chrome.pal.fg_rgb
                } else {
                    chrome.pal.muted_fg_rgb
                };
                // SAFETY: Styles child static label to match live dialog theme.
                unsafe {
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, COLORREF(fg));
                }
                return Some(LRESULT(chrome.bg_brush.0 as isize));
            }
            None
        }
        WM_CTLCOLOREDIT => {
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                let hdc = HDC(wparam.0 as *mut _);
                // SAFETY: Styles child borderless EDIT control to match recessed well.
                unsafe {
                    SetTextColor(hdc, COLORREF(chrome.pal.fg_rgb));
                    SetBkColor(hdc, COLORREF(chrome.pal.control_bg_rgb));
                }
                return Some(LRESULT(chrome.control_brush.0 as isize));
            }
            None
        }
        WM_DRAWITEM => {
            if lparam.0 != 0
                && let Some(chrome) = dialog_chrome_mut(hwnd)
            {
                // SAFETY: `lparam` points to a valid `DRAWITEMSTRUCT` during `WM_DRAWITEM`.
                let dis = unsafe { &*(lparam.0 as *const DrawItemStruct) };
                if dis.ctl_type == ODT_BUTTON {
                    let id = dis.ctl_id as usize;
                    let hovered = is_button_hovered(dis.hwnd_item);
                    if chrome.dropdowns.contains(id) {
                        draw_dropdown_field(
                            dis,
                            &chrome.pal,
                            chrome.pal.bg_rgb,
                            chrome.dropdowns.selected_label(id),
                            hovered,
                            chrome.dropdowns.is_open(id),
                            chrome.font_reg,
                        );
                    } else if chrome.toggle_states.iter().any(|&(tid, _)| tid == id) {
                        draw_chip_toggle(
                            dis,
                            &chrome.pal,
                            chrome.is_toggle_on(id),
                            chrome.pal.bg_rgb,
                            chrome.font_reg,
                            hovered,
                        );
                    } else {
                        let variant = chrome.button_variant(id);
                        let font = if variant == ButtonVariant::Primary {
                            chrome.font_semi
                        } else {
                            chrome.font_reg
                        };
                        draw_owner_button(
                            dis,
                            &chrome.pal,
                            variant,
                            chrome.pal.bg_rgb,
                            hovered,
                            font,
                        );
                    }
                    return Some(LRESULT(1));
                }
            }
            None
        }
        WM_DROPDOWN_PICK => {
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                let id = wparam.0;
                let idx = lparam.0.max(0) as usize;
                chrome.dropdowns.set_selected(id, idx);
                chrome.dropdowns.clear_open(id);
            }
            Some(LRESULT(0))
        }
        WM_DROPDOWN_CLOSED => {
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                chrome.dropdowns.clear_open(wparam.0);
            }
            Some(LRESULT(0))
        }
        WM_KEYDOWN => {
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 && chrome.cancel_id != 0 {
                    // SAFETY: Posts cancel command to dialog itself.
                    let _ = unsafe {
                        PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(chrome.cancel_id), LPARAM(0))
                    };
                    return Some(LRESULT(0));
                }
                if vk == VK_RETURN.0 && chrome.confirm_id != 0 {
                    // SAFETY: Posts confirm command to dialog itself.
                    let _ = unsafe {
                        PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(chrome.confirm_id), LPARAM(0))
                    };
                    return Some(LRESULT(0));
                }
            }
            None
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let notify = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if let Some(chrome) = dialog_chrome_mut(hwnd) {
                if notify == EN_SETFOCUS || notify == EN_KILLFOCUS {
                    let ctrl = HWND(lparam.0 as *mut _);
                    if chrome.edit_hwnds.contains(&ctrl) {
                        chrome.focused_edit = if notify == EN_SETFOCUS {
                            Some(ctrl)
                        } else if chrome.focused_edit == Some(ctrl) {
                            None
                        } else {
                            chrome.focused_edit
                        };
                        // SAFETY: Repaints dialog to update focus ring on active input well.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                        return Some(LRESULT(0));
                    }
                }
                if notify == EN_CHANGE && id == ID_PX_HEX_EDIT && chrome.swatch_rect.is_some() {
                    // SAFETY: Repaints live RGB swatch as user edits hex color.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return Some(LRESULT(0));
                }
                if notify == BN_CLICKED && chrome.dropdowns.contains(id) {
                    let pal = chrome.pal;
                    let font_reg = chrome.font_reg;
                    let font_semi = chrome.font_semi;
                    chrome
                        .dropdowns
                        .open_popup(hwnd, id, pal, font_reg, font_semi);
                    return Some(LRESULT(0));
                }
                if notify == BN_CLICKED && chrome.flip_toggle(id) {
                    let btn = HWND(lparam.0 as *mut _);
                    // SAFETY: Repaints toggled modifier chip immediately.
                    let _ = unsafe { InvalidateRect(Some(btn), None, false) };
                    return Some(LRESULT(0));
                }
            }
            None
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims heap `DialogChrome` on window destruction and zeroes `GWLP_USERDATA`.
            let raw = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            if raw != 0 {
                // SAFETY: Pointer was allocated via `Box::into_raw` in `create_styled_dialog`.
                let _ = unsafe { Box::from_raw(raw as *mut DialogChrome) };
            }
            None
        }
        _ => None,
    }
}

unsafe extern "system" fn rename_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                ID_RENAME_OK => {
                    let owner = dialog_chrome_mut(hwnd).map(|c| c.owner).unwrap_or_default();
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
    profile_bindings: Vec<(usize, HotkeyBinding)>,
    control_opt: Option<std::sync::Arc<crate::automation::control::Control>>,
) -> Result<(HotkeyThreadHandle, Vec<String>), String> {
    let (hotkey_tx, hotkey_rx) = mpsc::channel();
    let (handle, warnings) =
        HotkeyThreadHandle::spawn_with_profiles(bindings, profile_bindings, hotkey_tx)
            .map_err(|e| e.to_string())?;
    let hwnd_raw = hwnd.0 as isize;
    let _ = thread::Builder::new()
        .name("otto-hotkey-forward".to_string())
        .spawn(move || {
            while let Ok(ev) = hotkey_rx.recv() {
                let target = HWND(hwnd_raw as *mut _);
                let msg_id = match ev {
                    HotkeyEvent::Pressed(role) => {
                        // Cancel immediately on the forwarder thread before waking the UI thread.
                        if role == ControlHotkeyRole::EmergencyStop
                            && let Some(ref control) = control_opt
                        {
                            let cur_gen = control.snapshot().run_gen;
                            if cur_gen > 0 {
                                control.request_cancel(cur_gen);
                            }
                        }
                        hotkey_id(role)
                    }
                    HotkeyEvent::ProfilePressed(profile_idx) => profile_hotkey_id(profile_idx),
                };
                // SAFETY: Posts a custom notification message to the main window; safe
                // if the window is already being destroyed (Win32 returns an error).
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_HOTKEY_EVENT,
                        WPARAM(msg_id as usize),
                        LPARAM(0),
                    )
                };
            }
        });
    Ok((handle, warnings))
}

fn reregister_profile_hotkeys(owner: HWND, st: &mut AppWindowState) {
    let global_bindings = st.controller.hotkeys().to_vec();
    let profile_bindings = st.controller.profile_hotkey_bindings();
    let _ = st.hotkey_thread.take();
    match spawn_hotkey_thread(
        owner,
        global_bindings,
        profile_bindings,
        st.controller.control(),
    ) {
        Ok((handle, warnings)) => {
            st.hotkey_thread = Some(handle);
            st.controller.set_emergency_stop_available(true, None);
            for w in warnings {
                st.controller.log_error(w);
            }
        }
        Err(err) => {
            st.controller.set_emergency_stop_available(false, Some(err));
        }
    }
}

unsafe extern "system" fn profile_hotkey_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_PHK_SAVE | ID_PHK_CLEAR => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    let new_hk = if id == ID_PHK_CLEAR {
                        None
                    } else {
                        read_hotkey_row(
                            chrome,
                            ID_PHK_KEY,
                            ID_PHK_CTRL,
                            ID_PHK_SHIFT,
                            ID_PHK_ALT,
                            ID_PHK_WIN,
                        )
                        .map(|(key, modifiers)| HotkeyBinding {
                            role: ControlHotkeyRole::Toggle,
                            key,
                            modifiers,
                        })
                    };
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        if let Some(profile_id) = st.pending_hotkey_profile_id.clone() {
                            match st.controller.set_profile_hotkey(&profile_id, new_hk) {
                                Ok(()) => {
                                    st.pending_hotkey_profile_id = None;
                                    reregister_profile_hotkeys(owner, st);
                                    sync_ui(st);
                                    // SAFETY: Closes profile hotkey dialog cleanly after save/clear.
                                    let _ = unsafe { DestroyWindow(hwnd) };
                                }
                                Err(err) => {
                                    show_error(st, err.to_string());
                                    sync_ui(st);
                                }
                            }
                        }
                    }
                    LRESULT(0)
                }
                ID_PHK_CANCEL => {
                    // SAFETY: Closes profile hotkey dialog without applying changes.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                _ => LRESULT(0),
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes profile hotkey dialog cleanly on title-bar X.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_profile_hotkey_window(owner: HWND, profile_name: &str, current: Option<HotkeyBinding>) {
    let title = format!("Profile Hotkey — {profile_name}");
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoProfileHotkeyWindow",
        &title,
        420,
        196,
        profile_hotkey_wnd_proc,
        108,
        None,
        ID_PHK_SAVE,
        ID_PHK_CANCEL,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

    let key_items: Vec<String> = Key::ALL.iter().map(|k| k.label().to_string()).collect();
    let default_key = current.map(|b| b.key).unwrap_or(Key::F6);
    let key_idx = Key::ALL.iter().position(|&k| k == default_key).unwrap_or(0);
    let mods = current
        .map(|b| b.modifiers)
        .unwrap_or(HotkeyModifiers::NONE);

    chrome.add_label(dlg, hinstance, "Switch hotkey", 18, 21, 110, 20, true);
    chrome.add_dropdown(dlg, hinstance, ID_PHK_KEY, key_items, key_idx, 138, 18, 180);
    chrome.dropdowns.set_searchable(ID_PHK_KEY, true);
    chrome.add_chip(dlg, hinstance, "Ctrl", ID_PHK_CTRL, mods.ctrl, 138, 52, 56);
    chrome.add_chip(
        dlg,
        hinstance,
        "Shift",
        ID_PHK_SHIFT,
        mods.shift,
        200,
        52,
        56,
    );
    chrome.add_chip(dlg, hinstance, "Alt", ID_PHK_ALT, mods.alt, 262, 52, 56);
    chrome.add_chip(dlg, hinstance, "Win", ID_PHK_WIN, mods.win, 324, 52, 56);

    chrome.add_button(
        dlg,
        hinstance,
        "Clear",
        ID_PHK_CLEAR,
        ButtonVariant::Secondary,
        18,
        120,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Cancel",
        ID_PHK_CANCEL,
        ButtonVariant::Ghost,
        228,
        120,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Save",
        ID_PHK_SAVE,
        ButtonVariant::Primary,
        308,
        120,
        74,
        28,
    );

    finalize_styled_dialog(dlg, None);
}

fn read_hotkey_row(
    chrome: &DialogChrome,
    key_id: usize,
    ctrl_id: usize,
    shift_id: usize,
    alt_id: usize,
    win_id: usize,
) -> Option<(Key, HotkeyModifiers)> {
    let sel = chrome.dropdowns.selected(key_id);
    let key = *Key::ALL.get(sel)?;
    Some((
        key,
        HotkeyModifiers {
            ctrl: chrome.is_toggle_on(ctrl_id),
            alt: chrome.is_toggle_on(alt_id),
            shift: chrome.is_toggle_on(shift_id),
            win: chrome.is_toggle_on(win_id),
        },
    ))
}

unsafe extern "system" fn hotkeys_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_HK_APPLY => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    let Some((toggle_key, toggle_mods)) = read_hotkey_row(
                        chrome,
                        ID_HK_TOGGLE_KEY,
                        ID_HK_TOGGLE_CTRL,
                        ID_HK_TOGGLE_SHIFT,
                        ID_HK_TOGGLE_ALT,
                        ID_HK_TOGGLE_WIN,
                    ) else {
                        return LRESULT(0);
                    };
                    let Some((stop_key, stop_mods)) = read_hotkey_row(
                        chrome,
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
                                    st.controller.profile_hotkey_bindings(),
                                    st.controller.control(),
                                ) {
                                    Ok((handle, warnings)) => {
                                        st.hotkey_thread = Some(handle);
                                        st.controller.set_emergency_stop_available(true, None);
                                        for w in warnings {
                                            st.controller.log_error(w);
                                        }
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
                                            st.controller.profile_hotkey_bindings(),
                                            st.controller.control(),
                                        ) {
                                            Ok((restored, _)) => {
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
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoHotkeysWindow",
        "Global Hotkeys",
        428,
        248,
        hotkeys_wnd_proc,
        160,
        None,
        ID_HK_APPLY,
        ID_HK_CANCEL,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

    let key_items: Vec<String> = Key::ALL.iter().map(|k| k.label().to_string()).collect();

    let toggle_b = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::Toggle);
    let stop_b = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::EmergencyStop);

    let rows = [
        (
            18,
            "Start / Pause",
            toggle_b,
            Key::F8,
            ID_HK_TOGGLE_KEY,
            ID_HK_TOGGLE_CTRL,
            ID_HK_TOGGLE_SHIFT,
            ID_HK_TOGGLE_ALT,
            ID_HK_TOGGLE_WIN,
        ),
        (
            92,
            "Emergency Stop",
            stop_b,
            Key::F9,
            ID_HK_STOP_KEY,
            ID_HK_STOP_CTRL,
            ID_HK_STOP_SHIFT,
            ID_HK_STOP_ALT,
            ID_HK_STOP_WIN,
        ),
    ];

    for (y, label, binding, fallback, key_id, ctrl_id, shift_id, alt_id, win_id) in rows {
        chrome.add_label(dlg, hinstance, label, 18, y + 3, 118, 20, true);
        let default_key = binding.map(|b| b.key).unwrap_or(fallback);
        let key_idx = Key::ALL.iter().position(|&k| k == default_key).unwrap_or(0);
        chrome.add_dropdown(
            dlg,
            hinstance,
            key_id,
            key_items.clone(),
            key_idx,
            140,
            y,
            132,
        );
        chrome.dropdowns.set_searchable(key_id, true);
        let mods = binding.map(|b| b.modifiers).unwrap_or_default();
        chrome.add_chip(dlg, hinstance, "Ctrl", ctrl_id, mods.ctrl, 140, y + 32, 56);
        chrome.add_chip(
            dlg,
            hinstance,
            "Shift",
            shift_id,
            mods.shift,
            202,
            y + 32,
            56,
        );
        chrome.add_chip(dlg, hinstance, "Alt", alt_id, mods.alt, 264, y + 32, 56);
        chrome.add_chip(dlg, hinstance, "Win", win_id, mods.win, 326, y + 32, 56);
    }

    chrome.add_button(
        dlg,
        hinstance,
        "Cancel",
        ID_HK_CANCEL,
        ButtonVariant::Ghost,
        240,
        172,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Apply",
        ID_HK_APPLY,
        ButtonVariant::Primary,
        320,
        172,
        74,
        28,
    );

    finalize_styled_dialog(dlg, None);
}

fn format_path_ellipsis(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars || max_chars <= 4 {
        return path.to_string();
    }
    let tail: String = path.chars().skip(count - (max_chars - 3)).collect();
    format!("...{tail}")
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_SET_HOTKEYS_BTN => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        let bindings = st.controller.hotkeys().to_vec();
                        // SAFETY: Closes Settings dialog before opening Global Hotkeys dialog cleanly.
                        let _ = unsafe { DestroyWindow(hwnd) };
                        open_hotkeys_window(owner, &bindings);
                    }
                    LRESULT(0)
                }
                ID_SET_OPEN_FOLDER => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        if let Some(loc) = st.controller.storage_location() {
                            let verb = wide("open");
                            let dir_w = wide(&loc.dir.display().to_string());
                            // SAFETY: Opens the directory path directly via ShellExecuteW "open"
                            // with NUL-terminated UTF-16 strings (zero shell command injection).
                            unsafe {
                                ShellExecuteW(
                                    Some(hwnd),
                                    PCWSTR(verb.as_ptr()),
                                    PCWSTR(dir_w.as_ptr()),
                                    PCWSTR::null(),
                                    PCWSTR::null(),
                                    SW_SHOWNORMAL,
                                );
                            }
                        } else {
                            show_error(st, "No configuration folder is attached.".to_string());
                        }
                    }
                    LRESULT(0)
                }
                ID_SET_EXPORT_ALL => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        let path = st.controller.default_full_backup_path();
                        match st.controller.export_full_config_to_path(&path) {
                            Ok(()) => {
                                st.controller.log_info(format!(
                                    "Exported full backup to '{}'.",
                                    path.display()
                                ));
                                sync_ui(st);
                            }
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    LRESULT(0)
                }
                ID_SET_IMPORT_ALL => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        let path = st.controller.default_full_backup_path();
                        match st.controller.import_full_config_from_file(&path) {
                            Ok(()) => {
                                let new_theme = if st.controller.settings().dark_mode {
                                    ThemeMode::Dark
                                } else {
                                    ThemeMode::Light
                                };
                                if st.theme != new_theme {
                                    st.theme = new_theme;
                                    apply_theme_visual(st, owner);
                                    finish_theme_fade(st, owner);
                                }
                                reregister_profile_hotkeys(owner, st);
                                sync_ui(st);
                                // SAFETY: Closes Settings dialog cleanly after full import.
                                let _ = unsafe { DestroyWindow(hwnd) };
                            }
                            Err(err) => show_error(st, err.to_string()),
                        }
                    }
                    LRESULT(0)
                }
                ID_SET_SAVE => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    let dark_mode = chrome.dropdowns.selected(ID_SET_THEME_COMBO) == 0;
                    let minimize_to_tray = chrome.is_toggle_on(ID_SET_TRAY_CHK);
                    let keep_awake_while_running = chrome.is_toggle_on(ID_SET_KEEP_AWAKE_CHK);
                    let show_running_indicator = chrome.is_toggle_on(ID_SET_INDICATOR_CHK);
                    // SAFETY: Retrieves live `AppWindowState` pointer stored in owner's `GWLP_USERDATA`.
                    let st_ptr =
                        unsafe { GetWindowLongPtrW(owner, GWLP_USERDATA) } as *mut AppWindowState;
                    if !st_ptr.is_null() {
                        // SAFETY: Main UI thread owns `AppWindowState` exclusively during message dispatch.
                        let st = unsafe { &mut *st_ptr };
                        let new_theme = if dark_mode {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        };
                        st.controller.update_settings(AppSettings {
                            dark_mode,
                            minimize_to_tray,
                            keep_awake_while_running,
                            show_running_indicator,
                        });
                        if st.theme != new_theme {
                            st.theme = new_theme;
                            apply_theme_visual(st, owner);
                            finish_theme_fade(st, owner);
                        }
                        sync_ui(st);
                    }
                    // SAFETY: Closes Settings dialog cleanly after saving preferences.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                ID_SET_CLOSE => {
                    // SAFETY: Closes Settings dialog without saving changes.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                _ => LRESULT(0),
            }
        }
        WM_CLOSE => {
            // SAFETY: Closes Settings dialog cleanly on title-bar X.
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_settings_window(owner: HWND, st: &AppWindowState) {
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoSettingsWindow",
        "Settings",
        460,
        468,
        settings_wnd_proc,
        380,
        None,
        ID_SET_SAVE,
        ID_SET_CLOSE,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

    let settings = st.controller.settings();

    // Appearance
    chrome.add_label(dlg, hinstance, "Appearance", 20, 18, 130, 20, true);
    chrome.add_label(dlg, hinstance, "Theme", 20, 46, 90, 20, false);
    let theme_idx = if st.theme == ThemeMode::Dark { 0 } else { 1 };
    chrome.add_dropdown(
        dlg,
        hinstance,
        ID_SET_THEME_COMBO,
        vec!["Dark".to_string(), "Light".to_string()],
        theme_idx,
        120,
        42,
        140,
    );

    // Window & power behavior
    chrome.add_label(dlg, hinstance, "Window & Power", 20, 82, 160, 20, true);
    chrome.add_chip(
        dlg,
        hinstance,
        "Minimize / close to system tray",
        ID_SET_TRAY_CHK,
        settings.minimize_to_tray,
        20,
        106,
        250,
    );
    chrome.add_chip(
        dlg,
        hinstance,
        "Keep computer awake while running",
        ID_SET_KEEP_AWAKE_CHK,
        settings.keep_awake_while_running,
        20,
        136,
        266,
    );
    chrome.add_chip(
        dlg,
        hinstance,
        "Show on-screen running indicator",
        ID_SET_INDICATOR_CHK,
        settings.show_running_indicator,
        20,
        166,
        266,
    );

    // Global hotkeys summary + link
    chrome.add_label(dlg, hinstance, "Global Hotkeys", 20, 204, 150, 20, true);
    let bindings = st.controller.hotkeys();
    let toggle_txt = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::Toggle)
        .map(ToString::to_string)
        .unwrap_or_else(|| "Unset".to_string());
    let stop_txt = bindings
        .iter()
        .find(|b| b.role == ControlHotkeyRole::EmergencyStop)
        .map(ToString::to_string)
        .unwrap_or_else(|| "Unset".to_string());
    let hk_summary = format!("Start / Pause: {toggle_txt}  ·  Stop: {stop_txt}");
    chrome.add_label(dlg, hinstance, &hk_summary, 20, 228, 250, 20, false);
    chrome.add_button(
        dlg,
        hinstance,
        "Configure hotkeys…",
        ID_SET_HOTKEYS_BTN,
        ButtonVariant::Secondary,
        282,
        223,
        142,
        26,
    );

    // Storage info (read-only)
    chrome.add_label(
        dlg,
        hinstance,
        "Configuration Storage",
        20,
        260,
        180,
        20,
        true,
    );
    let storage_line = match st.controller.storage_location() {
        Some(loc) => {
            let mode = match loc.mode {
                StorageMode::Default => "Default",
                StorageMode::Portable => "Portable",
            };
            let path = format_path_ellipsis(&loc.config_path.display().to_string(), 46);
            format!("{mode}: {path}")
        }
        None => "In-memory only (no config file attached)".to_string(),
    };
    chrome.add_label(dlg, hinstance, &storage_line, 20, 282, 410, 18, false);
    chrome.add_button(
        dlg,
        hinstance,
        "Open folder",
        ID_SET_OPEN_FOLDER,
        ButtonVariant::Secondary,
        20,
        306,
        104,
        26,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Export all…",
        ID_SET_EXPORT_ALL,
        ButtonVariant::Secondary,
        132,
        306,
        104,
        26,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Import all…",
        ID_SET_IMPORT_ALL,
        ButtonVariant::Secondary,
        244,
        306,
        104,
        26,
    );

    // About
    chrome.add_label(
        dlg,
        hinstance,
        "Otto v0.5.0 · MIT License · Offline native Win32 (zero telemetry)",
        20,
        348,
        410,
        18,
        false,
    );

    // Footer buttons
    chrome.add_button(
        dlg,
        hinstance,
        "Close",
        ID_SET_CLOSE,
        ButtonVariant::Ghost,
        268,
        392,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Save",
        ID_SET_SAVE,
        ButtonVariant::Primary,
        350,
        392,
        74,
        28,
    );

    finalize_styled_dialog(dlg, None);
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
                    let _ = InvalidateRect(Some(dlg), None, false);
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
                    let _ = InvalidateRect(Some(dlg), None, false);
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
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_PX_SAMPLE => {
                    open_color_sample_overlay(hwnd);
                    LRESULT(0)
                }
                ID_PX_APPLY | ID_PX_CLEAR => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    let mode_idx = chrome.dropdowns.selected(ID_PX_MODE_COMBO);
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
                                // SAFETY: Queries valid dialog child EDIT controls.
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
    let swatch_rect = RECT {
        left: 66,
        top: 62,
        right: 92,
        bottom: 88,
    };
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoPixelConditionWindow",
        "Pixel Color Condition",
        408,
        252,
        pixel_cond_wnd_proc,
        156,
        Some(swatch_rect),
        ID_PX_APPLY,
        ID_PX_CANCEL,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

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

    chrome.add_label(dlg, hinstance, "X", 18, 20, 18, 18, false);
    let x_edit = chrome.add_edit(dlg, hinstance, &x_s, ID_PX_X_EDIT, 44, 20, 64);
    chrome.add_label(dlg, hinstance, "Y", 126, 20, 18, 18, false);
    chrome.add_edit(dlg, hinstance, &y_s, ID_PX_Y_EDIT, 152, 20, 64);
    chrome.add_button(
        dlg,
        hinstance,
        "Sample from screen",
        ID_PX_SAMPLE,
        ButtonVariant::Secondary,
        234,
        16,
        140,
        26,
    );

    chrome.add_label(dlg, hinstance, "Color", 18, 66, 42, 18, false);
    // Live anti-aliased RGB swatch sits at (66..92, 62..88).
    chrome.add_edit(dlg, hinstance, &hex_s, ID_PX_HEX_EDIT, 106, 66, 86);
    chrome.add_label(dlg, hinstance, "Tolerance", 210, 66, 66, 18, false);
    chrome.add_edit(dlg, hinstance, &tol_s, ID_PX_TOL_EDIT, 286, 66, 82);

    chrome.add_label(dlg, hinstance, "Match mode", 18, 112, 82, 18, false);
    let mode_items: Vec<String> = ColorMatchMode::ALL
        .iter()
        .map(|m| m.label().to_string())
        .collect();
    let m_idx = match current.map(|c| c.mode).unwrap_or_default() {
        ColorMatchMode::Equals => 0,
        ColorMatchMode::NotEquals => 1,
    };
    chrome.add_dropdown(
        dlg,
        hinstance,
        ID_PX_MODE_COMBO,
        mode_items,
        m_idx,
        106,
        108,
        148,
    );

    chrome.add_button(
        dlg,
        hinstance,
        "Clear",
        ID_PX_CLEAR,
        ButtonVariant::Secondary,
        18,
        168,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Cancel",
        ID_PX_CANCEL,
        ButtonVariant::Ghost,
        220,
        168,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Apply",
        ID_PX_APPLY,
        ButtonVariant::Primary,
        300,
        168,
        74,
        28,
    );

    finalize_styled_dialog(dlg, Some(x_edit));
}

unsafe extern "system" fn target_app_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(res) = handle_dialog_chrome_msg(hwnd, msg, wparam, lparam) {
        return res;
    }
    match msg {
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                ID_TGT_APPLY | ID_TGT_CLEAR => {
                    let Some(chrome) = dialog_chrome_mut(hwnd) else {
                        return LRESULT(0);
                    };
                    let owner = chrome.owner;
                    let policy_idx = chrome.dropdowns.selected(ID_TGT_POLICY_COMBO);
                    let stop_on_close = chrome.is_toggle_on(ID_TGT_STOP_ON_CLOSE);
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
                                    stop_on_close,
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
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoTargetAppWindow",
        "Target Application",
        416,
        294,
        target_app_wnd_proc,
        208,
        None,
        ID_TGT_APPLY,
        ID_TGT_CANCEL,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

    chrome.add_label(
        dlg,
        hinstance,
        "Process name (e.g. notepad.exe)",
        18,
        16,
        364,
        18,
        false,
    );
    let proc_initial = current
        .and_then(|r| r.process_name.as_deref())
        .unwrap_or("");
    let proc_edit = chrome.add_edit(dlg, hinstance, proc_initial, ID_TGT_PROC_EDIT, 24, 40, 352);

    chrome.add_label(
        dlg,
        hinstance,
        "Window title contains",
        18,
        74,
        364,
        18,
        false,
    );
    let title_initial = current
        .and_then(|r| r.title_contains.as_deref())
        .unwrap_or("");
    chrome.add_edit(
        dlg,
        hinstance,
        title_initial,
        ID_TGT_TITLE_EDIT,
        24,
        98,
        352,
    );

    chrome.add_label(dlg, hinstance, "On focus loss", 18, 134, 108, 18, false);
    let policy_items: Vec<String> = FocusLossPolicy::ALL
        .iter()
        .map(|p| p.label().to_string())
        .collect();
    let policy_idx = match current.map(|r| r.on_focus_loss).unwrap_or_default() {
        FocusLossPolicy::Skip => 0,
        FocusLossPolicy::Pause => 1,
        FocusLossPolicy::Stop => 2,
    };
    chrome.add_dropdown(
        dlg,
        hinstance,
        ID_TGT_POLICY_COMBO,
        policy_items,
        policy_idx,
        130,
        130,
        148,
    );

    let stop_on_close = current.is_some_and(|r| r.stop_on_close);
    chrome.add_chip(
        dlg,
        hinstance,
        "Stop if target window closes",
        ID_TGT_STOP_ON_CLOSE,
        stop_on_close,
        18,
        168,
        220,
    );

    chrome.add_button(
        dlg,
        hinstance,
        "Clear",
        ID_TGT_CLEAR,
        ButtonVariant::Secondary,
        18,
        218,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Cancel",
        ID_TGT_CANCEL,
        ButtonVariant::Ghost,
        228,
        218,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "Apply",
        ID_TGT_APPLY,
        ButtonVariant::Primary,
        308,
        218,
        74,
        28,
    );

    finalize_styled_dialog(dlg, Some(proc_edit));
}

fn open_rename_profile_window(owner: HWND, current_name: &str) {
    let Some((dlg, hinstance)) = create_styled_dialog(
        owner,
        "OttoRenameProfileWindow",
        "Rename Profile",
        340,
        158,
        rename_wnd_proc,
        76,
        None,
        ID_RENAME_OK,
        ID_RENAME_CANCEL,
    ) else {
        return;
    };
    let Some(chrome) = dialog_chrome_mut(dlg) else {
        return;
    };

    chrome.add_label(dlg, hinstance, "New profile name", 18, 16, 288, 18, false);
    let edit = chrome.add_edit(dlg, hinstance, current_name, ID_RENAME_EDIT, 24, 42, 276);
    chrome.add_button(
        dlg,
        hinstance,
        "Cancel",
        ID_RENAME_CANCEL,
        ButtonVariant::Ghost,
        152,
        86,
        74,
        28,
    );
    chrome.add_button(
        dlg,
        hinstance,
        "OK",
        ID_RENAME_OK,
        ButtonVariant::Primary,
        232,
        86,
        74,
        28,
    );

    finalize_styled_dialog(dlg, Some(edit));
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

fn apply_theme_visual(st: &mut AppWindowState, hwnd: HWND) {
    let palette = st.theme.palette();
    for brush in [
        &mut st.sidebar_brush,
        &mut st.card_brush,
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
    // SAFETY: Creates new solid docked panel surface brush.
    st.card_brush = unsafe { CreateSolidBrush(COLORREF(palette.card_bg_rgb)) };
    // SAFETY: Creates new solid divider border brush.
    st.border_brush = unsafe { CreateSolidBrush(COLORREF(palette.border_rgb)) };
    // SAFETY: Creates new solid main canvas background brush.
    st.bg_brush = unsafe { CreateSolidBrush(COLORREF(palette.bg_rgb)) };
    // SAFETY: Creates new solid control background brush.
    st.ctrl_bg_brush = unsafe { CreateSolidBrush(COLORREF(palette.control_bg_rgb)) };
    set_list_theme(
        st.profile_cb,
        palette,
        st.font_regular,
        st.font_semibold,
        st.font_small,
    );
    set_list_theme(
        st.list_hwnd,
        palette,
        st.font_regular,
        st.font_semibold,
        st.font_small,
    );
    set_log_theme(st.log_hwnd, palette, st.font_mono);

    // SAFETY: Repaints `hwnd` and all child controls synchronously without toggling `WS_VISIBLE`
    // via `WM_SETREDRAW(0)`, then flushes GDI so offscreen snapshot capture sees the full frame.
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        unsafe {
            let _ = RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
            let _ = GdiFlush();
        }
    }
}

fn finish_theme_fade(st: &mut AppWindowState, hwnd: HWND) {
    st.theme_fade.finish();
    // SAFETY: Kills transient theme fade timer immediately (zero idle CPU).
    let _ = unsafe { KillTimer(Some(hwnd), TIMER_THEME_FADE) };
    set_dwm_dark_mode(hwnd, st.theme == ThemeMode::Dark);
}

fn button_style_for_id(id: usize, pal: &super::model::ThemePalette) -> (ButtonVariant, u32) {
    match id {
        ID_BTN_CAPTION_MIN | ID_BTN_CAPTION_MAX | ID_BTN_SETTINGS => {
            (ButtonVariant::Caption, pal.sidebar_bg_rgb)
        }
        ID_BTN_CAPTION_CLOSE => (ButtonVariant::CaptionClose, pal.sidebar_bg_rgb),
        ID_BTN_TOGGLE_SIDEBAR | ID_BTN_PROF_MORE => (ButtonVariant::Ghost, pal.sidebar_bg_rgb),
        ID_BTN_NEW_PROF => (ButtonVariant::Secondary, pal.sidebar_bg_rgb),
        ID_BTN_TARGET_APP | ID_BTN_PIXEL_COND | ID_BTN_HOTKEYS | ID_BTN_THEME => {
            (ButtonVariant::GhostLeft, pal.sidebar_bg_rgb)
        }
        ID_BTN_START => (ButtonVariant::Primary, pal.bg_rgb),
        ID_BTN_STOP => (ButtonVariant::Ghost, pal.bg_rgb),
        ID_BTN_RECOVER => (ButtonVariant::Danger, pal.bg_rgb),
        ID_BTN_ADD => (ButtonVariant::GhostLeft, pal.bg_rgb),
        ID_BTN_UNDO | ID_BTN_REDO | ID_BTN_DUP_ACTION | ID_BTN_MOVE_UP | ID_BTN_MOVE_DOWN
        | ID_BTN_REMOVE | ID_BTN_RESTORE_HELP => (ButtonVariant::Ghost, pal.bg_rgb),
        ID_BTN_TOGGLE_LOG => (ButtonVariant::Ghost, pal.card_bg_rgb),
        _ => (ButtonVariant::Secondary, pal.bg_rgb),
    }
}

fn tooltip_for_hwnd(st: &AppWindowState, btn: HWND) -> Option<&'static str> {
    if btn == st.btn_toggle_sidebar {
        Some("Toggle sidebar")
    } else if btn == st.btn_settings {
        Some("Settings")
    } else if btn == st.theme_btn_hwnd {
        Some(match st.theme {
            ThemeMode::Dark => "Switch to light mode",
            ThemeMode::Light => "Switch to dark mode",
        })
    } else if btn == st.btn_prof_more {
        Some("Profile options (Rename, Duplicate, Delete, Templates, Import/Export)")
    } else if btn == st.btn_undo {
        Some("Undo")
    } else if btn == st.btn_redo {
        Some("Redo")
    } else if btn == st.btn_dup {
        Some("Duplicate action")
    } else if btn == st.btn_up {
        Some("Move action up")
    } else if btn == st.btn_down {
        Some("Move action down")
    } else if btn == st.btn_remove {
        Some("Remove action")
    } else if btn == st.toggle_log_hwnd {
        Some("Toggle activity panel")
    } else if btn == st.btn_restore_help {
        Some("Restore cursor info")
    } else if btn == st.btn_cap_min {
        Some("Minimize")
    } else if btn == st.btn_cap_max {
        Some("Maximize / Restore")
    } else if btn == st.btn_cap_close {
        Some("Close to tray")
    } else {
        None
    }
}

fn defer_move(hdwp: &mut HDWP, child: HWND, x: i32, y: i32, w: i32, h: i32) {
    if hdwp.0.is_null() {
        return;
    }
    // SAFETY: Appends atomic reposition/resize for `child` to active `HDWP` batch.
    if let Ok(next) = unsafe {
        DeferWindowPos(
            *hdwp,
            child,
            None,
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    } {
        *hdwp = next;
    }
}

fn defer_edit_well(hdwp: &mut HDWP, ed: HWND, x: i32, y: i32, w: i32, h: i32) {
    defer_move(hdwp, ed, x + 6, y + 4, (w - 12).max(16), (h - 8).max(14));
}

fn layout_workspace(hwnd: HWND, st: &AppWindowState) {
    let mut rect = RECT::default();
    // SAFETY: Reads main window client bounds.
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
        return;
    }
    let m = WorkspaceMetrics::compute(
        rect.right - rect.left,
        rect.bottom - rect.top,
        st.sidebar_cur_w,
        st.log_visible,
    );

    // SAFETY: Queries visibility — NEVER send `WM_SETREDRAW` before `ShowWindow(hwnd, SW_SHOW)`
    // because `WM_SETREDRAW(0)` clears `WS_VISIBLE` and leaves uninitialized desktop pixels!
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if visible {
        // SAFETY: Freezes intermediate child repaints during the `DeferWindowPos` batch.
        let _ = unsafe { SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(0)), Some(LPARAM(0))) };
    }

    let show_sb_children = m.sidebar_w >= SIDEBAR_W - 24;
    let sb_show = if show_sb_children {
        SW_SHOWNOACTIVATE
    } else {
        SW_HIDE
    };
    for ctrl in [
        st.btn_new_prof,
        st.profiles_hdr_hwnd,
        st.btn_prof_more,
        st.profile_cb,
        st.guards_hdr_hwnd,
        st.btn_target_app,
        st.guard_target_label,
        st.btn_pixel_cond,
        st.guard_pixel_label,
        st.btn_hotkeys,
        st.guard_hotkey_label,
    ] {
        // SAFETY: Immediately hides sidebar controls during collapse so they never smear
        // underneath the sliding workspace sheet; restores without stealing focus.
        let _ = unsafe { ShowWindow(ctrl, sb_show) };
    }

    // SAFETY: Begins atomic multi-child reposition batch (committed by `EndDeferWindowPos`).
    let Ok(mut hdwp) = (unsafe { BeginDeferWindowPos(128) }) else {
        if visible {
            // SAFETY: Always re-enables redraw before early return.
            let _ = unsafe { SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0))) };
        }
        return;
    };

    // 1. Integrated Title Bar (`0..TITLEBAR_H`)
    let cap_y = (TITLEBAR_H - CAPTION_BTN_H) / 2;
    defer_move(
        &mut hdwp,
        st.btn_toggle_sidebar,
        38,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );
    defer_move(
        &mut hdwp,
        st.breadcrumb_hwnd,
        74,
        9,
        (m.client_w - 74 - TITLEBAR_RIGHT_CLUSTER_W - 8).max(120),
        18,
    );
    let close_x = m.client_w - 8 - CAPTION_BTN_W;
    let max_x = close_x - CAPTION_BTN_GAP - CAPTION_BTN_W;
    let min_x = max_x - CAPTION_BTN_GAP - CAPTION_BTN_W;
    let theme_x = min_x - CAPTION_BTN_GAP - CAPTION_BTN_W;
    let settings_x = theme_x - CAPTION_BTN_GAP - CAPTION_BTN_W;
    defer_move(
        &mut hdwp,
        st.btn_settings,
        settings_x,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );
    defer_move(
        &mut hdwp,
        st.theme_btn_hwnd,
        theme_x,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );
    defer_move(
        &mut hdwp,
        st.btn_cap_min,
        min_x,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );
    defer_move(
        &mut hdwp,
        st.btn_cap_max,
        max_x,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );
    defer_move(
        &mut hdwp,
        st.btn_cap_close,
        close_x,
        cap_y,
        CAPTION_BTN_W,
        CAPTION_BTN_H,
    );

    // 2. Collapsible Left Sidebar
    if show_sb_children {
        defer_move(
            &mut hdwp,
            st.btn_new_prof,
            12,
            TITLEBAR_H + 12,
            m.sidebar_w - 24,
            28,
        );
        defer_move(
            &mut hdwp,
            st.profiles_hdr_hwnd,
            14,
            TITLEBAR_H + 54,
            120,
            18,
        );
        defer_move(
            &mut hdwp,
            st.btn_prof_more,
            m.sidebar_w - 36,
            TITLEBAR_H + 51,
            24,
            22,
        );
        defer_move(
            &mut hdwp,
            st.profile_cb,
            8,
            TITLEBAR_H + 78,
            m.sidebar_w - 16,
            152,
        );

        let g_y = TITLEBAR_H + 244;
        defer_move(&mut hdwp, st.guards_hdr_hwnd, 14, g_y, 140, 18);
        defer_move(
            &mut hdwp,
            st.btn_target_app,
            8,
            g_y + 24,
            m.sidebar_w - 16,
            26,
        );
        defer_move(
            &mut hdwp,
            st.guard_target_label,
            18,
            g_y + 50,
            m.sidebar_w - 28,
            28,
        );
        defer_move(
            &mut hdwp,
            st.btn_pixel_cond,
            8,
            g_y + 84,
            m.sidebar_w - 16,
            26,
        );
        defer_move(
            &mut hdwp,
            st.guard_pixel_label,
            34,
            g_y + 112,
            m.sidebar_w - 44,
            28,
        );
        defer_move(
            &mut hdwp,
            st.btn_hotkeys,
            8,
            g_y + 146,
            m.sidebar_w - 16,
            26,
        );
        defer_move(
            &mut hdwp,
            st.guard_hotkey_label,
            18,
            g_y + 174,
            m.sidebar_w - 28,
            18,
        );
    }

    // 3. Workspace Toolbar (`m.toolbar_y..m.panes_top`)
    let tb_y = m.toolbar_y + 6;
    defer_move(&mut hdwp, st.status_hwnd, m.ws_x + 14, tb_y + 2, 220, 22);
    let right_x = m.ws_right - 14;
    defer_move(&mut hdwp, st.btn_stop, right_x - 68, tb_y, 68, 26);
    defer_move(
        &mut hdwp,
        st.btn_start,
        right_x - 68 - 116 - 8,
        tb_y,
        116,
        26,
    );
    defer_move(
        &mut hdwp,
        st.mode_btn,
        right_x - 68 - 116 - 8 - 104 - 8,
        tb_y,
        104,
        26,
    );
    defer_move(
        &mut hdwp,
        st.btn_recover,
        right_x - 68 - 116 - 8 - 104 - 8 - 76 - 8,
        tb_y,
        76,
        26,
    );

    // 3b. Contextual Mode Strip (`m.mode_strip_y..m.panes_top`)
    let ms_y = m.mode_strip_y + 5;
    let ms_right = m.ws_right - 14;
    let mode = st.controller.mode();

    // Sequence controls (right-aligned in strip)
    defer_move(&mut hdwp, st.seq_apply_btn, ms_right - 56, ms_y - 1, 56, 24);
    let seq_cnt_x = ms_right - 56 - 52 - 8;
    defer_move(&mut hdwp, st.seq_count_edit, seq_cnt_x, ms_y + 2, 52, 18);
    defer_move(
        &mut hdwp,
        st.seq_count_label,
        seq_cnt_x - 44,
        ms_y + 3,
        40,
        18,
    );
    let seq_rep_x = if st.dropdowns.selected(ID_SEQ_REPEAT_COMBO) == 2 {
        seq_cnt_x - 44 - 96 - 10
    } else {
        ms_right - 56 - 96 - 8
    };
    defer_move(&mut hdwp, st.seq_repeat_btn, seq_rep_x, ms_y - 1, 96, 24);
    let seq_left_x = seq_rep_x - 58;
    defer_move(&mut hdwp, st.seq_repeat_label, seq_left_x, ms_y + 3, 54, 18);

    // Schedule controls (right-aligned in strip)
    defer_move(
        &mut hdwp,
        st.sched_apply_btn,
        ms_right - 56,
        ms_y - 1,
        56,
        24,
    );
    let mut sx = ms_right - 56 - 8;
    let sched_sel = st.dropdowns.selected(ID_SCHED_REC_COMBO);
    if sched_sel == 2 {
        sx -= 86;
        defer_move(&mut hdwp, st.sched_date_edit, sx, ms_y + 2, 86, 18);
        sx -= 38;
        defer_move(&mut hdwp, st.sched_date_label, sx, ms_y + 3, 34, 18);
        sx -= 8;
    } else if sched_sel == 3 {
        sx -= 92;
        defer_move(&mut hdwp, st.sched_days_edit, sx, ms_y + 2, 92, 18);
        sx -= 38;
        defer_move(&mut hdwp, st.sched_days_label, sx, ms_y + 3, 34, 18);
        sx -= 8;
    }
    sx -= 124;
    defer_move(&mut hdwp, st.sched_time_edit, sx, ms_y + 2, 124, 18);
    sx -= 38;
    defer_move(&mut hdwp, st.sched_time_label, sx, ms_y + 3, 34, 18);
    sx -= 100;
    defer_move(&mut hdwp, st.sched_rec_btn, sx, ms_y - 1, 92, 24);
    sx -= 58;
    defer_move(&mut hdwp, st.sched_rec_label, sx, ms_y + 3, 54, 18);
    let sched_left_x = sx;

    // Compute helper text width strictly from remaining space left of active mode controls
    // so `Repeat:` never overlaps regardless of window width or `Count`/`Once` selection.
    let hint_left = m.ws_x + 14;
    let hint_right_limit = match mode {
        RunMode::Interval => ms_right,
        RunMode::Sequence => seq_left_x - 12,
        RunMode::Scheduled => sched_left_x - 12,
    };
    let hint_w = (hint_right_limit - hint_left).max(0);
    defer_move(
        &mut hdwp,
        st.mode_hint_hwnd,
        hint_left,
        ms_y + 3,
        hint_w,
        18,
    );

    // 4. Center Pane: Actions List (`m.ws_x..m.split_x`)
    let act_w = (m.split_x - m.ws_x).max(200);
    let hdr_y = m.panes_top + 6;
    defer_move(
        &mut hdwp,
        st.actions_hdr_hwnd,
        m.ws_x + 14,
        hdr_y + 3,
        120,
        20,
    );
    let tb_r = m.split_x - 10;
    defer_move(&mut hdwp, st.btn_remove, tb_r - 26, hdr_y, 26, 24);
    defer_move(&mut hdwp, st.btn_down, tb_r - 26 * 2 - 2, hdr_y, 26, 24);
    defer_move(&mut hdwp, st.btn_up, tb_r - 26 * 3 - 4, hdr_y, 26, 24);
    defer_move(&mut hdwp, st.btn_dup, tb_r - 26 * 4 - 6, hdr_y, 26, 24);
    defer_move(&mut hdwp, st.btn_redo, tb_r - 26 * 5 - 8, hdr_y, 26, 24);
    defer_move(&mut hdwp, st.btn_undo, tb_r - 26 * 6 - 10, hdr_y, 26, 24);

    let list_top = m.panes_top + PANE_HDR_H;
    let list_h = (m.panes_bottom - list_top - 38).max(80);
    defer_move(
        &mut hdwp,
        st.list_hwnd,
        m.ws_x + 4,
        list_top,
        act_w - 8,
        list_h,
    );
    defer_move(
        &mut hdwp,
        st.btn_add,
        m.ws_x + 10,
        m.panes_bottom - 34,
        act_w - 20,
        28,
    );

    // 5. Right Pane: Action Settings Inspector (`m.split_x + 1..m.ws_right`)
    let ix = m.split_x + 16;
    let iw = (m.ws_right - ix - 16).max(320);
    defer_move(&mut hdwp, st.inspector_hdr_hwnd, ix, hdr_y + 3, 120, 20);
    let ir = ix + iw;
    defer_move(&mut hdwp, st.btn_update, ir - 64, hdr_y, 64, 24);
    defer_move(
        &mut hdwp,
        st.btn_test_action,
        ir - 64 - 52 - 6,
        hdr_y,
        52,
        24,
    );
    defer_move(
        &mut hdwp,
        st.btn_toggle_action,
        ir - 64 - 52 - 6 - 58 - 6,
        hdr_y,
        58,
        24,
    );

    // Row 1: Type + Name
    let y1 = m.panes_top + 42;
    defer_move(&mut hdwp, st.type_label_hwnd, ix, y1, 110, 16);
    defer_move(&mut hdwp, st.type_btn, ix, y1 + 18, 122, 26);
    defer_move(&mut hdwp, st.name_label_hwnd, ix + 132, y1, 120, 16);
    defer_edit_well(
        &mut hdwp,
        st.action_name_edit,
        ix + 132,
        y1 + 18,
        (iw - 132).max(120),
        26,
    );

    // Row 2: Contextual primary input (Keyboard / Mouse / Scroll / Type Text)
    let y2 = y1 + 54;
    defer_move(&mut hdwp, st.kb_key_label, ix, y2, 60, 16);
    defer_move(
        &mut hdwp,
        st.key_combo,
        ix,
        y2 + 18,
        (iw - 178).max(110),
        26,
    );
    defer_move(&mut hdwp, st.key_mode_label, ir - 170, y2, 60, 16);
    defer_move(&mut hdwp, st.key_mode_btn, ir - 170, y2 + 18, 74, 26);
    defer_move(&mut hdwp, st.btn_capture, ir - 88, y2 + 18, 88, 26);
    let y2b = y2 + 52;
    defer_move(&mut hdwp, st.ctrl_label, ix, y2b + 4, 30, 18);
    defer_move(&mut hdwp, st.cb_ctrl, ix + 30, y2b, 50, 24);
    defer_move(&mut hdwp, st.shift_label, ix + 88, y2b + 4, 34, 18);
    defer_move(&mut hdwp, st.cb_shift, ix + 122, y2b, 50, 24);
    defer_move(&mut hdwp, st.alt_label, ix + 180, y2b + 4, 24, 18);
    defer_move(&mut hdwp, st.cb_alt, ix + 204, y2b, 50, 24);
    defer_move(&mut hdwp, st.win_label, ix + 262, y2b + 4, 30, 18);
    defer_move(&mut hdwp, st.cb_win, ix + 292, y2b, 50, 24);

    // Mouse / Mouse Move
    defer_move(&mut hdwp, st.mouse_btn_label, ix, y2, 46, 16);
    defer_move(&mut hdwp, st.mouse_btn_combo, ix, y2 + 18, 84, 26);
    defer_move(&mut hdwp, st.mouse_pos_combo, ix + 92, y2 + 18, 108, 26);
    defer_move(&mut hdwp, st.btn_mouse_capture, ir - 156, y2 + 18, 74, 26);
    defer_move(&mut hdwp, st.btn_pick_pos, ir - 76, y2 + 18, 76, 26);

    defer_move(&mut hdwp, st.mouse_x_label, ix, y2b + 4, 16, 18);
    defer_edit_well(&mut hdwp, st.mouse_x_edit, ix + 18, y2b, 52, 24);
    defer_move(&mut hdwp, st.mouse_y_label, ix + 76, y2b + 4, 16, 18);
    defer_edit_well(&mut hdwp, st.mouse_y_edit, ix + 94, y2b, 52, 24);
    defer_move(&mut hdwp, st.chk_restore_cursor, ix + 154, y2b, 88, 24);
    defer_move(&mut hdwp, st.btn_restore_help, ix + 244, y2b + 1, 22, 22);
    defer_move(&mut hdwp, st.mouse_clicks_label, ir - 82, y2b + 4, 40, 18);
    defer_edit_well(&mut hdwp, st.mouse_clicks_edit, ir - 40, y2b, 40, 24);

    // Mouse Drag end coords & duration (reuses button dropdown + mouse_x/y as start + restore)
    defer_move(&mut hdwp, st.drag_end_x_label, ix + 92, y2, 42, 16);
    defer_edit_well(&mut hdwp, st.drag_end_x_edit, ix + 92, y2 + 18, 52, 26);
    defer_move(&mut hdwp, st.drag_end_y_label, ix + 150, y2, 42, 16);
    defer_edit_well(&mut hdwp, st.drag_end_y_edit, ix + 150, y2 + 18, 52, 26);
    defer_move(&mut hdwp, st.drag_dur_label, ix + 208, y2, 58, 16);
    defer_edit_well(&mut hdwp, st.drag_dur_edit, ix + 208, y2 + 18, 56, 26);

    defer_move(&mut hdwp, st.mouse_dx_label, ix, y2b + 4, 62, 18);
    defer_edit_well(&mut hdwp, st.mouse_dx_edit, ix + 64, y2b, 48, 24);
    defer_move(&mut hdwp, st.mouse_dy_label, ix + 120, y2b + 4, 56, 18);
    defer_edit_well(&mut hdwp, st.mouse_dy_edit, ix + 178, y2b, 48, 24);
    defer_move(&mut hdwp, st.mouse_px_label, ix + 230, y2b + 4, 22, 18);

    // Scroll
    defer_move(&mut hdwp, st.scroll_dir_label, ix, y2, 60, 16);
    defer_move(&mut hdwp, st.scroll_dir_combo, ix, y2 + 18, 108, 26);
    defer_move(&mut hdwp, st.scroll_amount_label, ix + 120, y2, 60, 16);
    defer_edit_well(&mut hdwp, st.scroll_amount_edit, ix + 120, y2 + 18, 72, 26);
    defer_move(&mut hdwp, st.scroll_hint_label, ix + 200, y2 + 22, 120, 18);

    // Type Text
    defer_move(&mut hdwp, st.text_label, ix, y2, 60, 16);
    defer_edit_well(&mut hdwp, st.text_edit, ix, y2 + 18, iw, 26);
    defer_move(&mut hdwp, st.text_hint_label, ix, y2b + 4, 140, 18);

    // Row 3: When + Interval / Trigger + Hold
    let y3 = y2b + 36;
    defer_move(&mut hdwp, st.when_label_hwnd, ix, y3, 60, 16);
    defer_move(&mut hdwp, st.when_btn, ix, y3 + 18, 108, 26);
    defer_move(&mut hdwp, st.hold_label_hwnd, ir - 92, y3, 92, 16);
    defer_edit_well(&mut hdwp, st.hold_edit, ir - 92, y3 + 18, 92, 26);

    let y4 = y3 + 52;
    defer_move(&mut hdwp, st.interval_label, ix, y4, 80, 16);
    defer_edit_well(&mut hdwp, st.interval_h_edit, ix, y4 + 18, 42, 26);
    defer_move(&mut hdwp, st.interval_h_unit, ix + 48, y4 + 22, 16, 18);
    defer_edit_well(&mut hdwp, st.interval_m_edit, ix + 68, y4 + 18, 42, 26);
    defer_move(&mut hdwp, st.interval_m_unit, ix + 116, y4 + 22, 18, 18);
    defer_edit_well(&mut hdwp, st.interval_s_edit, ix + 138, y4 + 18, 46, 26);
    defer_move(&mut hdwp, st.interval_s_unit, ix + 190, y4 + 22, 16, 18);
    defer_edit_well(&mut hdwp, st.interval_ms_edit, ix + 210, y4 + 18, 54, 26);
    defer_move(&mut hdwp, st.interval_ms_unit, ix + 270, y4 + 22, 26, 18);

    defer_move(&mut hdwp, st.trigger_target_label, ix, y4 + 22, 16, 18);
    defer_edit_well(&mut hdwp, st.trigger_target_edit, ix + 18, y4 + 18, 52, 26);
    defer_move(&mut hdwp, st.trigger_delay_label, ix + 82, y4 + 22, 72, 18);
    defer_edit_well(&mut hdwp, st.trigger_delay_edit, ix + 158, y4 + 18, 72, 26);

    // Row 4: Run options (Countdown, Max runs, Max dur, Immediate first)
    let y5 = y4 + 56;
    defer_move(&mut hdwp, st.countdown_label_hwnd, ix, y5, 82, 16);
    defer_edit_well(&mut hdwp, st.edit_countdown, ix, y5 + 18, 58, 24);
    defer_move(&mut hdwp, st.max_runs_label_hwnd, ix + 86, y5, 68, 16);
    defer_edit_well(&mut hdwp, st.edit_max_runs, ix + 86, y5 + 18, 58, 24);
    defer_move(&mut hdwp, st.max_dur_label_hwnd, ix + 160, y5, 78, 16);
    defer_edit_well(&mut hdwp, st.edit_max_dur, ix + 160, y5 + 18, 58, 24);
    defer_move(
        &mut hdwp,
        st.chk_immediate_first,
        ix + 230,
        y5 + 18,
        134,
        24,
    );

    // 6. Docked Bottom Activity Panel
    defer_move(
        &mut hdwp,
        st.activity_hdr_hwnd,
        m.ws_x + 14,
        m.activity_top + 6,
        100,
        18,
    );
    defer_move(
        &mut hdwp,
        st.toggle_log_hwnd,
        m.ws_right - 34,
        m.activity_top + 4,
        26,
        22,
    );
    if st.log_visible {
        let log_y = m.activity_top + ACTIVITY_HDR_H + 1;
        let log_h = (m.statusbar_y - log_y).max(24);
        defer_move(&mut hdwp, st.log_hwnd, m.ws_x + 1, log_y, m.ws_w - 2, log_h);
    }

    // 7. Bottom Status Bar
    defer_move(
        &mut hdwp,
        st.stats_hwnd,
        m.ws_x + 14,
        m.statusbar_y + 5,
        (m.ws_w - 28).max(160),
        16,
    );

    // SAFETY: Atomically commits all repositioned child windows; only unfreezes & repaints
    // when `hwnd` is already visible.
    unsafe {
        let _ = EndDeferWindowPos(hdwp);
        let _ = ShowWindow(
            st.log_hwnd,
            if st.log_visible {
                SW_SHOWNOACTIVATE
            } else {
                SW_HIDE
            },
        );
        if visible {
            let _ = SendMessageW(hwnd, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
            let _ = RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }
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
                if cmd != ID_BTN_THEME
                    && matches!(notify, BN_CLICKED | EN_SETFOCUS | EN_CHANGE)
                    && st.theme_fade.is_active()
                {
                    finish_theme_fade(st, hwnd);
                }
                if notify == EN_SETFOCUS || notify == EN_KILLFOCUS {
                    let edit_hwnd = HWND(lparam.0 as *mut _);
                    if st.edit_hwnds.contains(&edit_hwnd) {
                        st.focused_edit = if notify == EN_SETFOCUS {
                            Some(edit_hwnd)
                        } else if st.focused_edit == Some(edit_hwnd) {
                            None
                        } else {
                            st.focused_edit
                        };
                        // SAFETY: Repaints input well focus border cleanly.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
                    }
                    return LRESULT(0);
                }
                if notify == BN_CLICKED && st.dropdowns.contains(cmd) {
                    let pal = st.theme.palette();
                    st.dropdowns
                        .open_popup(hwnd, cmd, pal, st.font_regular, st.font_semibold);
                    return LRESULT(0);
                }
                match cmd {
                    ID_BTN_TOGGLE_SIDEBAR => {
                        st.sidebar_open = !st.sidebar_open;
                        st.sidebar_anim_from = st.sidebar_cur_w;
                        st.sidebar_anim_to = if st.sidebar_open { SIDEBAR_W } else { 0 };
                        st.sidebar_anim_start = Some(Instant::now());
                        // SAFETY: Starts 220ms cubic ease-in-out timer (10ms interval, killed on completion).
                        let _ = unsafe { SetTimer(Some(hwnd), TIMER_SIDEBAR_ANIM, 10, None) };
                    }
                    ID_BTN_CAPTION_MIN => {
                        // SAFETY: Minimizes window cleanly (hides to tray via `WM_SIZE`).
                        let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                    }
                    ID_BTN_CAPTION_MAX => {
                        // SAFETY: Queries maximized state of the valid main window handle.
                        let cmd_show = if unsafe { IsZoomed(hwnd) }.as_bool() {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        };
                        // SAFETY: `hwnd` is the valid main window; toggles maximize/restore state.
                        let _ = unsafe { ShowWindow(hwnd, cmd_show) };
                    }
                    ID_BTN_CAPTION_CLOSE => {
                        // SAFETY: Sends `WM_CLOSE` (hides to tray unless `allow_exit`).
                        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                    }
                    ID_CHK_RESTORE_CURSOR if notify == BN_CLICKED => {
                        st.restore_cursor_checked = !st.restore_cursor_checked;
                        st.restore_knob_from = st.restore_knob_t;
                        st.restore_anim_start = Some(Instant::now());
                        // SAFETY: Starts snappy 110ms quartic ease-out toggle slide timer (killed on completion).
                        let _ = unsafe { SetTimer(Some(hwnd), TIMER_TOGGLE_ANIM, 10, None) };
                    }
                    ID_CHK_IMMEDIATE_FIRST if notify == BN_CLICKED => {
                        st.immediate_first_checked = !st.immediate_first_checked;
                        st.immediate_knob_from = st.immediate_knob_t;
                        st.immediate_anim_start = Some(Instant::now());
                        // SAFETY: Starts snappy 110ms quartic ease-out toggle slide timer (killed on completion).
                        let _ = unsafe { SetTimer(Some(hwnd), TIMER_TOGGLE_ANIM, 10, None) };
                    }
                    ID_BTN_PROF_MORE => {
                        // SAFETY: `GetDlgItem` returns the valid `More` button child HWND.
                        let anchor = unsafe { GetDlgItem(Some(hwnd), ID_BTN_PROF_MORE as i32) }
                            .unwrap_or(hwnd);
                        let mut rect = RECT::default();
                        // SAFETY: `anchor` is a valid HWND and `rect` is writable.
                        let _ = unsafe { GetWindowRect(anchor, &mut rect) };
                        let idle = st.controller.snapshot().phase == Phase::Idle;
                        let prof_count = st.controller.profiles().profiles.len();
                        let items = vec![
                            MenuItem::action("Rename\u{2026}", ID_BTN_RENAME_PROF, idle),
                            MenuItem::action("Duplicate", MENU_PROF_DUPLICATE, idle),
                            MenuItem::action("Profile hotkey\u{2026}", MENU_PROF_HOTKEY, idle),
                            MenuItem::separator(),
                            MenuItem::action(
                                "Template: Keep Active",
                                MENU_PROF_TPL_KEEP_ACTIVE,
                                idle,
                            ),
                            MenuItem::action(
                                "Template: Fast Left Clicker",
                                MENU_PROF_TPL_CLICKER,
                                idle,
                            ),
                            MenuItem::action(
                                "Template: Dashboard Refresh",
                                MENU_PROF_TPL_REFRESH,
                                idle,
                            ),
                            MenuItem::separator(),
                            MenuItem::action("Import\u{2026}", ID_BTN_IMPORT, idle),
                            MenuItem::action("Export\u{2026}", ID_BTN_EXPORT, true),
                            MenuItem::separator(),
                            MenuItem::destructive(
                                "Delete profile",
                                ID_BTN_DEL_PROF,
                                idle && prof_count > 1,
                            ),
                        ];
                        show_context_menu(
                            hwnd,
                            rect.left,
                            rect.bottom + 4,
                            items,
                            st.theme.palette(),
                            st.font_regular,
                        );
                    }
                    MENU_PROF_DUPLICATE => match st.controller.duplicate_active_profile() {
                        Ok(_) => sync_ui(st),
                        Err(err) => show_error(st, err.to_string()),
                    },
                    MENU_PROF_HOTKEY => {
                        let active = st.controller.profiles().active_profile();
                        let pid = active.id.clone();
                        let pname = active.name.clone();
                        let cur_hk = active.hotkey;
                        st.pending_hotkey_profile_id = Some(pid);
                        open_profile_hotkey_window(hwnd, &pname, cur_hk);
                    }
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
                    ID_SEQ_APPLY => {
                        let mode_idx = st.dropdowns.selected(ID_SEQ_REPEAT_COMBO);
                        let count_raw = get_edit_text(st.seq_count_edit);
                        match parse_sequence_repeat_fields(mode_idx, &count_raw) {
                            Ok(repeat) => match st.controller.set_sequence_repeat(repeat) {
                                Ok(()) => {
                                    st.controller.log_info(format!(
                                        "Sequence repeat updated to {repeat:?}."
                                    ));
                                    sync_ui(st);
                                }
                                Err(err) => show_error(st, err.to_string()),
                            },
                            Err(msg) => show_error(st, msg),
                        }
                    }
                    ID_SCHED_APPLY => {
                        let rec_idx = st.dropdowns.selected(ID_SCHED_REC_COMBO);
                        let time_raw = get_edit_text(st.sched_time_edit);
                        let date_raw = get_edit_text(st.sched_date_edit);
                        let days_raw = get_edit_text(st.sched_days_edit);
                        match parse_schedule_plan_fields_ext(
                            rec_idx, &time_raw, &date_raw, &days_raw,
                        ) {
                            Ok(plan) => match st.controller.set_schedule_plan(plan) {
                                Ok(()) => {
                                    st.controller.log_info(format!(
                                        "Schedule updated ({}).",
                                        time_raw.trim()
                                    ));
                                    sync_ui(st);
                                }
                                Err(err) => show_error(st, err.to_string()),
                            },
                            Err(msg) => show_error(st, msg),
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
                            reregister_profile_hotkeys(hwnd, st);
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
                    ID_BTN_SETTINGS => {
                        st.tooltip.hide();
                        open_settings_window(hwnd, st);
                    }
                    ID_BTN_THEME => {
                        st.tooltip.hide();
                        let animating = st.theme_fade.prepare_transition(hwnd);
                        st.theme = st.theme.toggle();
                        let mut s = *st.controller.settings();
                        s.dark_mode = st.theme == ThemeMode::Dark;
                        st.controller.update_settings(s);
                        apply_theme_visual(st, hwnd);
                        sync_running_indicator(st);
                        if animating && st.theme_fade.commit_transition(hwnd) {
                            // SAFETY: Starts smooth 150ms cross-fade timer (8ms interval, killed on completion).
                            let _ = unsafe { SetTimer(Some(hwnd), TIMER_THEME_FADE, 8, None) };
                        } else {
                            finish_theme_fade(st, hwnd);
                        }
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
                                set_list_selected(st.list_hwnd, Some(new_idx));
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
                                set_list_selected(st.list_hwnd, Some(new_idx));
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
                                set_list_selected(st.list_hwnd, Some(new_idx));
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
                                st.immediate_first_checked,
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
                        let btn_text = wide(if st.log_visible {
                            "\u{2304}"
                        } else {
                            "\u{2303}"
                        });
                        // SAFETY: Updates collapse chevron on Activity panel header.
                        let _ = unsafe {
                            SetWindowTextW(st.toggle_log_hwnd, PCWSTR(btn_text.as_ptr()))
                        };
                        layout_workspace(hwnd, st);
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
                    other => {
                        let count = st.controller.profiles().profiles.len();
                        if let Some(idx) = profile_index_from_menu_id(other, count) {
                            let target_id = st.controller.profiles().profiles[idx].id.clone();
                            if let Err(err) = st.controller.select_profile(&target_id) {
                                show_error(st, err.to_string());
                            } else {
                                sync_ui(st);
                            }
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_DROPDOWN_PICK => {
            if let Some(st) = window_state_mut(hwnd) {
                if st.theme_fade.is_active() {
                    finish_theme_fade(st, hwnd);
                }
                let id = wparam.0;
                let idx = lparam.0.max(0) as usize;
                st.dropdowns.clear_open(id);
                st.dropdowns.set_selected(id, idx);
                match id {
                    ID_MODE_COMBO => {
                        let target_mode = match idx {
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
                            st.dropdowns.set_selected(ID_MODE_COMBO, prev);
                        } else {
                            sync_mode_controls_from_controller(st);
                            layout_workspace(hwnd, st);
                            sync_ui(st);
                        }
                    }
                    ID_SEQ_REPEAT_COMBO => {
                        sync_mode_strip(st);
                        layout_workspace(hwnd, st);
                        // For Infinite / Once, apply immediately when Idle so switching feels instant.
                        if idx == 0 || idx == 1 {
                            let repeat = if idx == 0 {
                                SequenceRepeat::Infinite
                            } else {
                                SequenceRepeat::Once
                            };
                            if let Err(err) = st.controller.set_sequence_repeat(repeat) {
                                show_error(st, err.to_string());
                                sync_mode_controls_from_controller(st);
                            } else {
                                sync_ui(st);
                            }
                        }
                    }
                    ID_SCHED_REC_COMBO => {
                        sync_mode_strip(st);
                        layout_workspace(hwnd, st);
                    }
                    ID_TYPE_COMBO | ID_MOUSE_POS_COMBO | ID_WHEN_COMBO | ID_KEY_MODE_COMBO => {
                        sync_editor_visibility(st);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_DROPDOWN_CLOSED => {
            if let Some(st) = window_state_mut(hwnd) {
                st.dropdowns.clear_open(wparam.0);
            }
            LRESULT(0)
        }
        WM_HOTKEY_EVENT => {
            if let Some(st) = window_state_mut(hwnd) {
                let id = wparam.0 as i32;
                if let Some(role) = role_from_id(id) {
                    st.controller.handle_hotkey_event(role);
                    sync_ui(st);
                } else if let Some(profile_idx) = profile_index_from_id(id) {
                    st.controller.handle_profile_hotkey(profile_idx);
                    sync_ui(st);
                }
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
        WM_LIST_SELCHANGE => {
            if let Some(st) = window_state_mut(hwnd) {
                if st.theme_fade.is_active() {
                    finish_theme_fade(st, hwnd);
                }
                let cid = wparam.0;
                let idx = lparam.0.max(0) as usize;
                if cid == ID_PROFILE_COMBO {
                    if let Some(prof) = st.controller.profiles().profiles.get(idx) {
                        let id = prof.id.clone();
                        if let Err(err) = st.controller.select_profile(&id) {
                            show_error(st, err.to_string());
                        } else {
                            sync_ui(st);
                        }
                    }
                } else if cid == ID_ACTION_LIST {
                    load_action_into_editor(st, idx);
                }
            }
            LRESULT(0)
        }
        WM_LIST_REORDER => {
            if let Some(st) = window_state_mut(hwnd) {
                let from = wparam.0;
                let to = lparam.0.max(0) as usize;
                if let Err(err) = st.controller.reorder_profile(from, to) {
                    show_error(st, err.to_string());
                } else {
                    sync_ui(st);
                }
            }
            LRESULT(0)
        }
        WM_LIST_RCLICK => {
            if let Some(st) = window_state_mut(hwnd) {
                let mut pt = POINT::default();
                // SAFETY: Queries current cursor screen coordinates for context menu placement.
                let _ = unsafe { GetCursorPos(&mut pt) };
                let cid = wparam.0;
                let idle = st.controller.snapshot().phase == Phase::Idle;
                let pal = st.theme.palette();
                let font = st.font_regular;

                if cid == ID_ACTION_LIST {
                    let actions = st.controller.actions();
                    let count = actions.len();
                    let sel = if lparam.0 >= 0 {
                        Some(lparam.0 as usize)
                    } else {
                        get_list_selected(st.list_hwnd)
                    }
                    .filter(|&i| i < count);
                    let has_sel = sel.is_some();
                    let toggle_lbl = match sel.and_then(|i| actions.get(i)) {
                        Some(a) if a.enabled => "Disable",
                        Some(_) => "Enable",
                        None => "Enable / Disable",
                    };
                    let can_up = idle && sel.is_some_and(|i| i > 0);
                    let can_down = idle && sel.is_some_and(|i| i + 1 < count);
                    let items = vec![
                        MenuItem::action("Test action", ID_BTN_TEST_ACTION, idle && has_sel),
                        MenuItem::action(toggle_lbl, ID_BTN_TOGGLE_ACTION, idle && has_sel),
                        MenuItem::separator(),
                        MenuItem::action("Duplicate", ID_BTN_DUP_ACTION, idle && has_sel),
                        MenuItem::action("Move up", ID_BTN_MOVE_UP, can_up),
                        MenuItem::action("Move down", ID_BTN_MOVE_DOWN, can_down),
                        MenuItem::separator(),
                        MenuItem::destructive("Remove", ID_BTN_REMOVE, idle && has_sel),
                    ];
                    show_context_menu(hwnd, pt.x, pt.y, items, pal, font);
                } else if cid == ID_PROFILE_COMBO {
                    let prof_count = st.controller.profiles().profiles.len();
                    let items = vec![
                        MenuItem::action("New profile", ID_BTN_NEW_PROF, idle),
                        MenuItem::action("Rename\u{2026}", ID_BTN_RENAME_PROF, idle),
                        MenuItem::action("Duplicate", MENU_PROF_DUPLICATE, idle),
                        MenuItem::action("Profile hotkey\u{2026}", MENU_PROF_HOTKEY, idle),
                        MenuItem::separator(),
                        MenuItem::action("Import\u{2026}", ID_BTN_IMPORT, idle),
                        MenuItem::action("Export\u{2026}", ID_BTN_EXPORT, true),
                        MenuItem::separator(),
                        MenuItem::destructive(
                            "Delete profile",
                            ID_BTN_DEL_PROF,
                            idle && prof_count > 1,
                        ),
                    ];
                    show_context_menu(hwnd, pt.x, pt.y, items, pal, font);
                }
            }
            LRESULT(0)
        }
        WM_TOOLTIP_HOVER => {
            if let Some(st) = window_state_mut(hwnd) {
                let btn = HWND(wparam.0 as *mut _);
                if let Some(tip) = tooltip_for_hwnd(st, btn) {
                    st.tooltip
                        .show_for(btn, tip, st.theme.palette(), st.font_small);
                }
            }
            LRESULT(0)
        }
        WM_TOOLTIP_LEAVE => {
            if let Some(st) = window_state_mut(hwnd) {
                st.tooltip.hide();
            }
            LRESULT(0)
        }
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && lparam.0 != 0 {
                // SAFETY: `WM_NCCALCSIZE` with `wparam != 0` passes a writable `NCCALCSIZE_PARAMS`.
                let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                // SAFETY: When maximized, clamp client rect to monitor work area so edges don't bleed.
                if unsafe { IsZoomed(hwnd) }.as_bool() {
                    // SAFETY: `hwnd` is a valid window handle; `MONITOR_DEFAULTTONEAREST` always returns a monitor.
                    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    // SAFETY: `hmon` is returned by `MonitorFromWindow` and `mi.cbSize` is initialized.
                    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                        params.rgrc[0] = mi.rcWork;
                    }
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            // SAFETY: Converts screen cursor point to client coordinates for hit testing.
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let mut rect = RECT::default();
            // SAFETY: Queries client bounds.
            let _ = unsafe { GetClientRect(hwnd, &mut rect) };
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            if !zoomed {
                let b = 6;
                let left = pt.x < b;
                let right = pt.x >= w - b;
                let top = pt.y < b;
                let bottom = pt.y >= h - b;
                if top && left {
                    return LRESULT(HTTOPLEFT as isize);
                }
                if top && right {
                    return LRESULT(HTTOPRIGHT as isize);
                }
                if bottom && left {
                    return LRESULT(HTBOTTOMLEFT as isize);
                }
                if bottom && right {
                    return LRESULT(HTBOTTOMRIGHT as isize);
                }
                if left {
                    return LRESULT(HTLEFT as isize);
                }
                if right {
                    return LRESULT(HTRIGHT as isize);
                }
                if top {
                    return LRESULT(HTTOP as isize);
                }
                if bottom {
                    return LRESULT(HTBOTTOM as isize);
                }
            }
            if pt.y >= 0 && pt.y < TITLEBAR_H && pt.x >= 70 && pt.x < w - TITLEBAR_RIGHT_CLUSTER_W {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_TIMER => {
            if let Some(st) = window_state_mut(hwnd) {
                match wparam.0 {
                    TIMER_SIDEBAR_ANIM => {
                        if let Some(start) = st.sidebar_anim_start {
                            let t = (start.elapsed().as_secs_f32() / SIDEBAR_ANIM_SECS).min(1.0);
                            let ease = if t < 0.5 {
                                4.0 * t * t * t
                            } else {
                                1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                            };
                            st.sidebar_cur_w = st.sidebar_anim_from
                                + (((st.sidebar_anim_to - st.sidebar_anim_from) as f32) * ease)
                                    .round() as i32;
                            if t >= 1.0 {
                                st.sidebar_cur_w = st.sidebar_anim_to;
                                st.sidebar_anim_start = None;
                                // SAFETY: Kills transient animation timer immediately (zero idle CPU).
                                let _ = unsafe { KillTimer(Some(hwnd), TIMER_SIDEBAR_ANIM) };
                            }
                            layout_workspace(hwnd, st);
                        } else {
                            // SAFETY: Kills stray timer immediately.
                            let _ = unsafe { KillTimer(Some(hwnd), TIMER_SIDEBAR_ANIM) };
                        }
                    }
                    TIMER_TOGGLE_ANIM => {
                        let mut any_active = false;
                        if let Some(start) = st.restore_anim_start {
                            let t = (start.elapsed().as_secs_f32() / TOGGLE_ANIM_SECS).min(1.0);
                            let ease = 1.0 - (1.0 - t).powi(4);
                            let target = if st.restore_cursor_checked { 1.0 } else { 0.0 };
                            st.restore_knob_t =
                                st.restore_knob_from + (target - st.restore_knob_from) * ease;
                            // SAFETY: Repaints sliding toggle switch.
                            let _ =
                                unsafe { InvalidateRect(Some(st.chk_restore_cursor), None, false) };
                            if t >= 1.0 {
                                st.restore_knob_t = target;
                                st.restore_anim_start = None;
                            } else {
                                any_active = true;
                            }
                        }
                        if let Some(start) = st.immediate_anim_start {
                            let t = (start.elapsed().as_secs_f32() / TOGGLE_ANIM_SECS).min(1.0);
                            let ease = 1.0 - (1.0 - t).powi(4);
                            let target = if st.immediate_first_checked { 1.0 } else { 0.0 };
                            st.immediate_knob_t =
                                st.immediate_knob_from + (target - st.immediate_knob_from) * ease;
                            // SAFETY: Repaints sliding toggle switch.
                            let _ = unsafe {
                                InvalidateRect(Some(st.chk_immediate_first), None, false)
                            };
                            if t >= 1.0 {
                                st.immediate_knob_t = target;
                                st.immediate_anim_start = None;
                            } else {
                                any_active = true;
                            }
                        }
                        if !any_active {
                            // SAFETY: Kills transient toggle timer immediately (zero idle CPU).
                            let _ = unsafe { KillTimer(Some(hwnd), TIMER_TOGGLE_ANIM) };
                        }
                    }
                    TIMER_THEME_FADE if !st.theme_fade.tick() => {
                        finish_theme_fade(st, hwnd);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if lparam.0 != 0 {
                // SAFETY: `WM_GETMINMAXINFO` passes a valid writable `MINMAXINFO` pointer.
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                mmi.ptMinTrackSize.x = 860;
                mmi.ptMinTrackSize.y = 600;
            }
            LRESULT(0)
        }
        WM_MOVE => {
            if let Some(st) = window_state_mut(hwnd)
                && st.theme_fade.is_active()
            {
                finish_theme_fade(st, hwnd);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(st) = window_state_mut(hwnd)
                && st.theme_fade.is_active()
            {
                finish_theme_fade(st, hwnd);
            }
            if wparam.0 == SIZE_MINIMIZED {
                let to_tray = window_state_mut(hwnd)
                    .is_none_or(|st| st.controller.settings().minimize_to_tray);
                if to_tray {
                    // SAFETY: Minimizing hides the window to the system tray when enabled in Settings.
                    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
            } else if let Some(st) = window_state_mut(hwnd) {
                layout_workspace(hwnd, st);
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let mouse_msg = (lparam.0 as u32) & 0xFFFF;
            if mouse_msg == WM_RBUTTONUP {
                let (phase, names, active_idx) = if let Some(st) = window_state_mut(hwnd) {
                    let phase = st.controller.snapshot().phase;
                    let store = st.controller.profiles();
                    let names: Vec<String> =
                        store.profiles.iter().map(|p| p.name.clone()).collect();
                    let active_idx = store
                        .profiles
                        .iter()
                        .position(|p| p.id == store.active_profile_id);
                    (phase, names, active_idx)
                } else {
                    (Phase::Idle, Vec::new(), None)
                };
                show_tray_menu(hwnd, phase, &names, active_idx);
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
            if let Some(st) = window_state_mut(hwnd)
                && st.theme_fade.is_active()
            {
                finish_theme_fade(st, hwnd);
            }
            let (allow_exit, minimize_to_tray) = window_state_mut(hwnd)
                .map(|st| (st.allow_exit, st.controller.settings().minimize_to_tray))
                .unwrap_or((true, false));
            if allow_exit || !minimize_to_tray {
                // SAFETY: Destroys our own window on explicit exit or when minimize-to-tray is disabled.
                let _ = unsafe { DestroyWindow(hwnd) };
            } else {
                // SAFETY: Closing hides to tray without terminating the process when enabled in Settings.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
            LRESULT(0)
        }
        WM_DRAWITEM => {
            if let Some(st) = window_state_mut(hwnd)
                && lparam.0 != 0
            {
                // SAFETY: `WM_DRAWITEM` passes a valid `DRAWITEMSTRUCT` pointer in `lparam`.
                let dis = unsafe { &*(lparam.0 as *const DrawItemStruct) };
                let pal = st.theme.palette();
                match dis.ctl_type {
                    ODT_BUTTON => {
                        let id = dis.ctl_id as usize;
                        if id == ID_BTN_THEME {
                            draw_theme_icon_button(
                                dis,
                                &pal,
                                st.theme == ThemeMode::Dark,
                                is_button_hovered(dis.hwnd_item),
                            );
                        } else if id == ID_BTN_SETTINGS {
                            draw_gear_icon_button(dis, &pal, is_button_hovered(dis.hwnd_item));
                        } else if id == ID_BTN_CAPTION_MIN {
                            draw_caption_icon_button(
                                dis,
                                &pal,
                                CaptionIcon::Minimize,
                                is_button_hovered(dis.hwnd_item),
                            );
                        } else if id == ID_BTN_CAPTION_MAX {
                            // SAFETY: Queries maximized state of `hwnd` to select Restore vs Maximize vector icon.
                            let icon = if unsafe { IsZoomed(hwnd) }.as_bool() {
                                CaptionIcon::Restore
                            } else {
                                CaptionIcon::Maximize
                            };
                            draw_caption_icon_button(
                                dis,
                                &pal,
                                icon,
                                is_button_hovered(dis.hwnd_item),
                            );
                        } else if id == ID_BTN_CAPTION_CLOSE {
                            draw_caption_icon_button(
                                dis,
                                &pal,
                                CaptionIcon::Close,
                                is_button_hovered(dis.hwnd_item),
                            );
                        } else if st.dropdowns.contains(id) {
                            draw_dropdown_field(
                                dis,
                                &pal,
                                pal.bg_rgb,
                                st.dropdowns.selected_label(id),
                                is_button_hovered(dis.hwnd_item),
                                st.dropdowns.is_open(id),
                                st.font_regular,
                            );
                        } else if id == ID_CHK_RESTORE_CURSOR || id == ID_CHK_IMMEDIATE_FIRST {
                            let knob_t = if id == ID_CHK_RESTORE_CURSOR {
                                st.restore_knob_t
                            } else {
                                st.immediate_knob_t
                            };
                            draw_toggle_switch(
                                dis,
                                &pal,
                                pal.bg_rgb,
                                knob_t,
                                is_button_hovered(dis.hwnd_item),
                                st.font_regular,
                            );
                        } else {
                            let (variant, parent_bg) = button_style_for_id(id, &pal);
                            let font = if matches!(variant, ButtonVariant::Primary) {
                                st.font_semibold
                            } else {
                                st.font_regular
                            };
                            draw_owner_button(
                                dis,
                                &pal,
                                variant,
                                parent_bg,
                                is_button_hovered(dis.hwnd_item),
                                font,
                            );
                        }
                        return LRESULT(1);
                    }
                    ODT_STATIC if dis.ctl_id as usize == ID_STATUS_LABEL => {
                        draw_status_indicator(dis, &pal, st.last_phase, st.font_regular);
                        return LRESULT(1);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            if let Some(st) = window_state_mut(hwnd) {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: Pairs `BeginPaint` with `EndPaint`.
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rect = RECT::default();
                // SAFETY: Reads client bounds of `hwnd`.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let w = (rect.right - rect.left).max(1);
                let h = (rect.bottom - rect.top).max(1);
                let m = WorkspaceMetrics::compute(w, h, st.sidebar_cur_w, st.log_visible);
                let pal = st.theme.palette();
                let pixel_color = st.controller.pixel_condition().map(|c| c.color);
                // Double-buffered offscreen paint eliminates chrome/border flicker completely.
                // SAFETY: Creates compatible memory DC + bitmap, renders chrome, blits to `hdc`,
                // and restores/deletes every temporary GDI handle before `EndPaint`.
                unsafe {
                    let mem_dc = CreateCompatibleDC(Some(hdc));
                    let bmp = CreateCompatibleBitmap(hdc, w, h);
                    let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));
                    paint_workspace_chrome(
                        hwnd,
                        mem_dc,
                        m,
                        &pal,
                        pixel_color,
                        st.log_visible,
                        &st.edit_hwnds,
                        st.focused_edit,
                    );
                    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
                    let _ = SelectObject(mem_dc, old_bmp);
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                    let _ = DeleteDC(mem_dc);
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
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
                let is_panel = st.panel_statics.contains(&child);
                let is_muted = st.muted_statics.contains(&child);
                let fg = if is_muted {
                    pal.muted_fg_rgb
                } else {
                    pal.fg_rgb
                };
                let (bg, brush) = if is_sidebar {
                    (pal.sidebar_bg_rgb, st.sidebar_brush)
                } else if is_panel {
                    (pal.card_bg_rgb, st.card_brush)
                } else {
                    (pal.bg_rgb, st.bg_brush)
                };
                // SAFETY: Sets text and background colors on the provided child DC.
                unsafe { SetTextColor(hdc, COLORREF(fg)) };
                // SAFETY: Sets background color matching sidebar, panel, or main canvas.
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
                // SAFETY: Sets text and background colors on the provided edit/listbox DC.
                unsafe { SetTextColor(hdc, COLORREF(pal.fg_rgb)) };
                // SAFETY: Sets background color matching flat control surface.
                unsafe { SetBkColor(hdc, COLORREF(pal.control_bg_rgb)) };
                return LRESULT(st.ctrl_bg_brush.0 as isize);
            }
            // SAFETY: Delegates to default handler if state is unavailable.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            // SAFETY: Ensures transient animation timers are killed before teardown.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_SIDEBAR_ANIM);
                let _ = KillTimer(Some(hwnd), TIMER_TOGGLE_ANIM);
                let _ = KillTimer(Some(hwnd), TIMER_THEME_FADE);
            }
            if let Some(st) = window_state_mut(hwnd) {
                st.theme_fade.destroy();
                st.tooltip.destroy();
                st.running_indicator.destroy();
                if let Some(hotkeys) = st.hotkey_thread.take() {
                    hotkeys.shutdown();
                }
                let _ = st.controller.shutdown(SHUTDOWN_TIMEOUT);
                if let Some(mut tray) = st.tray.take() {
                    tray.remove();
                }
                let _ = st.session_guard.take();
                st.keep_awake.set_active(false);
                for brush in [
                    &mut st.sidebar_brush,
                    &mut st.card_brush,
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
                    &mut st.font_semibold,
                    &mut st.font_small,
                    &mut st.font_mono,
                ] {
                    if !font.0.is_null() {
                        // SAFETY: Frees our created GDI font on shutdown.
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

    // Initialize GDI+ once for anti-aliased rendering; shut down cleanly on drop.
    let _gdiplus = GdiPlusGuard::start();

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
    // SAFETY: `IDI_APPLICATION` is a valid predefined system icon resource with null module handle.
    .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
    .unwrap_or_default();
    // SAFETY: Loads standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();

    let class_name = wide("OttoMainWindow");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `wc` is properly initialized and `class_name` is NUL-terminated UTF-16.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err("RegisterClassExW failed".to_string());
    }

    let title = wide("Otto");
    // Custom non-client chrome via `WM_NCCALCSIZE` + `WM_NCHITTEST` preserves native
    // Win11 rounded corners, shadow, Snap, border resizing, and maximize/minimize.
    let style = WS_OVERLAPPED
        | WS_THICKFRAME
        | WS_SYSMENU
        | WS_MINIMIZEBOX
        | WS_MAXIMIZEBOX
        | WS_CLIPCHILDREN;
    // SAFETY: Creates the top-level flat workspace window on the UI thread.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1080,
            740,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| e.to_string())?;

    apply_dwm_dark_mode(hwnd, true);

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
    let initial_theme = if controller.settings().dark_mode {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    apply_dwm_dark_mode(hwnd, initial_theme == ThemeMode::Dark);
    let initial_snap = controller.snapshot();

    // Use Windows 11's crisp optical-size UI and monospace fonts (GDI automatically
    // substitutes Segoe UI / Consolas on older Windows 10 builds without them).
    let ui_font = wide("Segoe UI Variable Text");
    let mono_font = wide("Cascadia Mono");
    let make_font = |face: &[u16], height: i32, weight: i32| -> HFONT {
        // SAFETY: Creates a ClearType GDI font freed in `WM_DESTROY`.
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
                PCWSTR(face.as_ptr()),
            )
        }
    };
    let font_regular = make_font(&ui_font, -14, 500);
    let font_semibold = make_font(&ui_font, -14, 600);
    let font_small = make_font(&ui_font, -12, 500);
    let font_mono = make_font(&mono_font, -13, 400);
    let f_reg = font_regular.0 as isize;
    let f_semi = font_semibold.0 as isize;
    let f_small = font_small.0 as isize;

    let pal = initial_theme.palette();
    let mut sidebar_statics: Vec<isize> = Vec::new();
    let mut panel_statics: Vec<isize> = Vec::new();
    let mut muted_statics: Vec<isize> = Vec::new();
    let mut edit_hwnds: Vec<HWND> = Vec::new();
    let mut dropdowns = DropdownRegistry::default();

    let make_owner_btn = |text: &str, id: usize| -> HWND {
        let btn = create_child(
            "BUTTON",
            text,
            WINDOW_STYLE(BS_OWNERDRAW as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            0,
            0,
            24,
            24,
            hwnd,
            id,
            hinstance,
            f_reg,
        );
        install_button_hover(btn);
        btn
    };

    let mut make_dropdown = |id: usize, items: Vec<String>, selected: usize| -> HWND {
        let btn = make_owner_btn("", id);
        dropdowns.register(id, btn, items, selected);
        btn
    };

    let mut make_edit = |text: &str, id: usize| -> HWND {
        let ed = create_child(
            "EDIT",
            text,
            WINDOW_STYLE(ES_AUTOHSCROLL as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            0,
            0,
            40,
            16,
            hwnd,
            id,
            hinstance,
            f_reg,
        );
        edit_hwnds.push(ed);
        ed
    };

    let mut make_muted_label = |text: &str| -> HWND {
        let lbl = create_child(
            "STATIC",
            text,
            WINDOW_STYLE(0),
            WINDOW_EX_STYLE(0),
            0,
            0,
            60,
            16,
            hwnd,
            0,
            hinstance,
            f_small,
        );
        muted_statics.push(lbl.0 as isize);
        lbl
    };

    // 1. Integrated Custom Title Bar Controls
    let btn_toggle_sidebar = make_owner_btn("\u{25E7}", ID_BTN_TOGGLE_SIDEBAR);
    let breadcrumb_hwnd = create_child(
        "STATIC",
        &format!("Profiles / {}", controller.profiles().active_profile().name),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        240,
        18,
        hwnd,
        0,
        hinstance,
        f_reg,
    );
    sidebar_statics.push(breadcrumb_hwnd.0 as isize);

    let btn_cap_min = make_owner_btn("", ID_BTN_CAPTION_MIN);
    let btn_cap_max = make_owner_btn("", ID_BTN_CAPTION_MAX);
    let btn_cap_close = make_owner_btn("", ID_BTN_CAPTION_CLOSE);

    // 2. Collapsible Left Sidebar Controls
    let btn_new_prof = make_owner_btn("+ New profile", ID_BTN_NEW_PROF);
    let profiles_hdr_hwnd = create_child(
        "STATIC",
        "Profiles",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        120,
        18,
        hwnd,
        0,
        hinstance,
        f_semi,
    );
    sidebar_statics.push(profiles_hdr_hwnd.0 as isize);

    let btn_prof_more = make_owner_btn("\u{00B7}\u{00B7}\u{00B7}", ID_BTN_PROF_MORE);
    let profile_cb = create_custom_list(
        hwnd,
        hinstance,
        ID_PROFILE_COMBO,
        ListKind::Profiles,
        0,
        0,
        188,
        150,
        pal,
        font_regular,
        font_semibold,
        font_small,
    );
    set_list_reorderable(profile_cb, true);

    let guards_hdr_hwnd = create_child(
        "STATIC",
        "Guards",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        120,
        18,
        hwnd,
        0,
        hinstance,
        f_semi,
    );
    sidebar_statics.push(guards_hdr_hwnd.0 as isize);

    let btn_target_app = make_owner_btn("Target application", ID_BTN_TARGET_APP);
    let guard_target_label = create_child(
        "STATIC",
        &format_target_app_badge(controller.target_rule()),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        160,
        28,
        hwnd,
        0,
        hinstance,
        f_small,
    );
    sidebar_statics.push(guard_target_label.0 as isize);

    let btn_pixel_cond = make_owner_btn("Pixel colour", ID_BTN_PIXEL_COND);
    let guard_pixel_label = create_child(
        "STATIC",
        &format_pixel_condition_badge(controller.pixel_condition()),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        140,
        28,
        hwnd,
        0,
        hinstance,
        f_small,
    );
    sidebar_statics.push(guard_pixel_label.0 as isize);

    let btn_hotkeys = make_owner_btn("Hotkeys", ID_BTN_HOTKEYS);
    let guard_hotkey_label = create_child(
        "STATIC",
        &format!(
            "{} / {}",
            controller.hotkey_label(ControlHotkeyRole::Toggle),
            controller.hotkey_label(ControlHotkeyRole::EmergencyStop)
        ),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        160,
        18,
        hwnd,
        0,
        hinstance,
        f_small,
    );
    sidebar_statics.push(guard_hotkey_label.0 as isize);

    let theme_btn_hwnd = make_owner_btn("", ID_BTN_THEME);
    let btn_settings = make_owner_btn("", ID_BTN_SETTINGS);

    // 3. Workspace Toolbar Controls
    let status_hwnd = create_child(
        "STATIC",
        &initial_snap.status_text,
        WINDOW_STYLE(SS_OWNERDRAW),
        WINDOW_EX_STYLE(0),
        0,
        0,
        200,
        22,
        hwnd,
        ID_STATUS_LABEL,
        hinstance,
        f_reg,
    );
    install_no_erase(status_hwnd);
    let mode_btn = make_dropdown(
        ID_MODE_COMBO,
        SAMPLE_MODES.iter().map(|s| (*s).to_string()).collect(),
        0,
    );
    // 3b. Contextual Mode Strip controls (Interval / Sequence / Schedule)
    let mode_hint_hwnd =
        make_muted_label("Each enabled action repeats independently on its own timer.");
    let seq_repeat_label = make_muted_label("Repeat:");
    let seq_repeat_btn = make_dropdown(
        ID_SEQ_REPEAT_COMBO,
        vec![
            "Infinite".to_string(),
            "Once".to_string(),
            "Count".to_string(),
        ],
        1,
    );
    let seq_count_label = make_muted_label("Times:");
    let seq_count_edit = make_edit("3", ID_SEQ_COUNT_EDIT);
    let seq_apply_btn = make_owner_btn("Apply", ID_SEQ_APPLY);

    let sched_rec_label = make_muted_label("Repeat:");
    let sched_rec_btn = make_dropdown(
        ID_SCHED_REC_COMBO,
        vec![
            "Daily".to_string(),
            "Weekdays".to_string(),
            "Once".to_string(),
            "Custom".to_string(),
        ],
        0,
    );
    let sched_time_label = make_muted_label("Time:");
    let sched_time_edit = make_edit("09:00:00", ID_SCHED_TIME_EDIT);
    let sched_date_label = make_muted_label("Date:");
    let sched_date_edit = make_edit("2026-12-31", ID_SCHED_DATE_EDIT);
    let sched_days_label = make_muted_label("Days:");
    let sched_days_edit = make_edit("Mon,Wed,Fri", ID_SCHED_DAYS_EDIT);
    let sched_apply_btn = make_owner_btn("Apply", ID_SCHED_APPLY);
    let btn_start = make_owner_btn("\u{25B6} Start  F8", ID_BTN_START);
    let btn_stop = make_owner_btn("\u{25A1} Stop", ID_BTN_STOP);
    let btn_recover = make_owner_btn("Recover", ID_BTN_RECOVER);
    // SAFETY: Hidden and disabled unless `Phase::Faulted` occurs.
    unsafe {
        let _ = EnableWindow(btn_recover, false);
        let _ = ShowWindow(btn_recover, SW_HIDE);
    }

    // 4. Center Pane: Actions List + Icon Toolbar + Inline Add
    let actions_hdr_hwnd = create_child(
        "STATIC",
        "Actions",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        120,
        20,
        hwnd,
        0,
        hinstance,
        f_semi,
    );
    let btn_undo = make_owner_btn("\u{21B6}", ID_BTN_UNDO);
    // SAFETY: Disabled until an undoable edit occurs.
    let _ = unsafe { EnableWindow(btn_undo, false) };
    let btn_redo = make_owner_btn("\u{21B7}", ID_BTN_REDO);
    // SAFETY: Disabled until an edit is undone.
    let _ = unsafe { EnableWindow(btn_redo, false) };
    let btn_dup = make_owner_btn("\u{25A2}", ID_BTN_DUP_ACTION);
    let btn_up = make_owner_btn("\u{2191}", ID_BTN_MOVE_UP);
    let btn_down = make_owner_btn("\u{2193}", ID_BTN_MOVE_DOWN);
    let btn_remove = make_owner_btn("\u{2715}", ID_BTN_REMOVE);

    let list_hwnd = create_custom_list(
        hwnd,
        hinstance,
        ID_ACTION_LIST,
        ListKind::Actions,
        0,
        0,
        300,
        200,
        pal,
        font_regular,
        font_semibold,
        font_small,
    );
    let btn_add = make_owner_btn("+ Add action", ID_BTN_ADD);

    // 5. Right Pane: Action Settings Inspector
    let inspector_hdr_hwnd = create_child(
        "STATIC",
        "Action settings",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        120,
        20,
        hwnd,
        0,
        hinstance,
        f_semi,
    );
    let btn_toggle_action = make_owner_btn("On/Off", ID_BTN_TOGGLE_ACTION);
    let btn_test_action = make_owner_btn("Test", ID_BTN_TEST_ACTION);
    let btn_update = make_owner_btn("Update", ID_BTN_UPDATE);

    let type_label_hwnd = make_muted_label("Type");
    let type_btn = make_dropdown(
        ID_TYPE_COMBO,
        [
            "Keyboard",
            "Mouse",
            "Scroll",
            "Mouse Move",
            "Type Text",
            "Mouse Drag",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
        0,
    );
    let name_label_hwnd = make_muted_label("Name (optional)");
    let action_name_edit = make_edit("", ID_EDIT_ACTION_NAME);

    // Keyboard controls
    let kb_key_label = make_muted_label("Key");
    let mut key_items = Vec::with_capacity(Key::ALL.len() + 1);
    key_items.push(STANDALONE_MODIFIER_KEY_LABEL.to_string());
    for key in Key::ALL {
        key_items.push(key.label().to_string());
    }
    let default_key_idx = Key::ALL.iter().position(|&k| k == Key::Space).unwrap_or(0) + 1;
    let key_combo = make_dropdown(ID_KEY_COMBO, key_items, default_key_idx);
    let key_mode_label = make_muted_label("Mode");
    let key_mode_btn = make_dropdown(
        ID_KEY_MODE_COMBO,
        vec!["Tap".to_string(), "Down".to_string(), "Up".to_string()],
        0,
    );
    let btn_capture = make_owner_btn("Capture", ID_BTN_CAPTURE);

    let mod_items = || {
        ["Off", "L", "R"]
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>()
    };
    let ctrl_label = make_muted_label("Ctrl");
    let cb_ctrl = make_dropdown(ID_CHK_CTRL, mod_items(), 0);
    let shift_label = make_muted_label("Shift");
    let cb_shift = make_dropdown(ID_CHK_SHIFT, mod_items(), 0);
    let alt_label = make_muted_label("Alt");
    let cb_alt = make_dropdown(ID_CHK_ALT, mod_items(), 0);
    let win_label = make_muted_label("Win");
    let cb_win = make_dropdown(ID_CHK_WIN, mod_items(), 0);

    // Mouse / Mouse Move controls
    let mouse_btn_label = make_muted_label("Button");
    let mouse_btn_combo = make_dropdown(
        ID_MOUSE_BTN_COMBO,
        MouseButton::ALL
            .iter()
            .map(|b| b.label().to_string())
            .collect(),
        0,
    );
    let mouse_pos_combo = make_dropdown(
        ID_MOUSE_POS_COMBO,
        ["Current", "Fixed (X, Y)", "Relative"]
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        0,
    );
    let btn_mouse_capture = make_owner_btn("Capture", ID_BTN_MOUSE_CAPTURE);
    let btn_pick_pos = make_owner_btn("Pick Pos", ID_BTN_PICK_POS);

    let mouse_x_label = make_muted_label("X");
    let mouse_x_edit = make_edit("0", ID_EDIT_MOUSE_X);
    let mouse_y_label = make_muted_label("Y");
    let mouse_y_edit = make_edit("0", ID_EDIT_MOUSE_Y);
    let chk_restore_cursor = make_owner_btn("Restore", ID_CHK_RESTORE_CURSOR);
    let btn_restore_help = make_owner_btn("\u{24D8}", ID_BTN_RESTORE_HELP);
    let mouse_clicks_label = make_muted_label("Clicks");
    let mouse_clicks_edit = make_edit("1", ID_EDIT_CLICKS);
    let drag_end_x_label = make_muted_label("End X");
    let drag_end_x_edit = make_edit("400", ID_EDIT_DRAG_END_X);
    let drag_end_y_label = make_muted_label("End Y");
    let drag_end_y_edit = make_edit("200", ID_EDIT_DRAG_END_Y);
    let drag_dur_label = make_muted_label("Dur (ms)");
    let drag_dur_edit = make_edit("300", ID_EDIT_DRAG_DUR);

    let mouse_dx_label = make_muted_label("dX (right+)");
    let mouse_dx_edit = make_edit("0", ID_EDIT_MOUSE_DX);
    let mouse_dy_label = make_muted_label("dY (up+)");
    let mouse_dy_edit = make_edit("0", ID_EDIT_MOUSE_DY);
    let mouse_px_label = make_muted_label("px");

    // Scroll controls
    let scroll_dir_label = make_muted_label("Direction");
    let scroll_dir_combo = make_dropdown(
        ID_SCROLL_DIR_COMBO,
        ["Up", "Down", "Right", "Left"]
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        0,
    );
    let scroll_amount_label = make_muted_label("Amount");
    let scroll_amount_edit = make_edit("120", ID_EDIT_SCROLL_AMOUNT);
    let scroll_hint_label = make_muted_label("(120 = 1 notch)");

    // Type Text controls
    let text_label = make_muted_label("Text");
    let text_edit = make_edit("", ID_EDIT_TYPE_TEXT);
    let text_hint_label = make_muted_label("Typed text is never logged.");

    // Trigger + Interval + Hold controls
    let when_label_hwnd = make_muted_label("When");
    let when_btn = make_dropdown(
        ID_WHEN_COMBO,
        [
            "On interval",
            "Before #",
            "After #",
            "On start",
            "On completion",
            "After elapsed",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect(),
        0,
    );
    let hold_label_hwnd = make_muted_label("Hold duration (s)");
    let hold_edit = make_edit("0", ID_EDIT_HOLD);

    let interval_label = make_muted_label("Interval");
    let interval_h_edit = make_edit("0", ID_EDIT_INTERVAL_H);
    let interval_h_unit = make_muted_label("h");
    let interval_m_edit = make_edit("0", ID_EDIT_INTERVAL_M);
    let interval_m_unit = make_muted_label("m");
    let interval_s_edit = make_edit("10", ID_EDIT_INTERVAL_S);
    let interval_s_unit = make_muted_label("s");
    let interval_ms_edit = make_edit("0", ID_EDIT_INTERVAL_MS);
    let interval_ms_unit = make_muted_label("ms");

    let trigger_target_label = make_muted_label("#");
    let trigger_target_edit = make_edit("1", ID_EDIT_TRIGGER_TARGET);
    let trigger_delay_label = make_muted_label("Delay (ms)");
    let trigger_delay_edit = make_edit("0", ID_EDIT_TRIGGER_DELAY);

    // Run Options
    let countdown_label_hwnd = make_muted_label("Countdown (s)");
    let edit_countdown = make_edit("0", ID_EDIT_COUNTDOWN);
    let max_runs_label_hwnd = make_muted_label("Max runs");
    let edit_max_runs = make_edit("", ID_EDIT_MAX_RUNS);
    let max_dur_label_hwnd = make_muted_label("Max dur (s)");
    let edit_max_dur = make_edit("", ID_EDIT_MAX_DUR);
    let chk_immediate_first = make_owner_btn("Immediate first", ID_CHK_IMMEDIATE_FIRST);

    // 6. Docked Bottom Activity Panel + Status Bar
    let activity_hdr_hwnd = create_child(
        "STATIC",
        "Activity",
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        100,
        18,
        hwnd,
        0,
        hinstance,
        f_semi,
    );
    panel_statics.push(activity_hdr_hwnd.0 as isize);

    let toggle_log_hwnd = make_owner_btn("\u{2304}", ID_BTN_TOGGLE_LOG);
    let log_hwnd = create_custom_log(hwnd, hinstance, ID_LOG_EDIT, 0, 0, 400, 100, pal, font_mono);

    let stats_hwnd = create_child(
        "STATIC",
        &initial_snap.stats.format_summary(),
        WINDOW_STYLE(0),
        WINDOW_EX_STYLE(0),
        0,
        0,
        500,
        16,
        hwnd,
        ID_STATS_LABEL,
        hinstance,
        f_small,
    );
    muted_statics.extend([
        breadcrumb_hwnd.0 as isize,
        profiles_hdr_hwnd.0 as isize,
        guards_hdr_hwnd.0 as isize,
        guard_target_label.0 as isize,
        guard_pixel_label.0 as isize,
        guard_hotkey_label.0 as isize,
        mode_hint_hwnd.0 as isize,
        seq_repeat_label.0 as isize,
        seq_count_label.0 as isize,
        sched_rec_label.0 as isize,
        sched_time_label.0 as isize,
        sched_date_label.0 as isize,
        stats_hwnd.0 as isize,
    ]);

    // 7. Tray, Session Lock Notification, Global Hotkeys, Theme Brushes & Tooltips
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
        controller.profile_hotkey_bindings(),
        controller.control(),
    ) {
        Ok((handle, warnings)) => {
            controller.set_emergency_stop_available(true, None);
            for w in warnings {
                controller.log_error(w);
            }
            Some(handle)
        }
        Err(err) => {
            controller.set_emergency_stop_available(false, Some(err));
            None
        }
    };

    // SAFETY: Creates initial solid Dark-first theme brushes freed in `WM_DESTROY`.
    let sidebar_brush = unsafe { CreateSolidBrush(COLORREF(pal.sidebar_bg_rgb)) };
    // SAFETY: Creates initial solid docked panel surface brush.
    let card_brush = unsafe { CreateSolidBrush(COLORREF(pal.card_bg_rgb)) };
    // SAFETY: Creates initial 1px divider border brush.
    let border_brush = unsafe { CreateSolidBrush(COLORREF(pal.border_rgb)) };
    // SAFETY: Creates initial main canvas background brush.
    let bg_brush = unsafe { CreateSolidBrush(COLORREF(pal.bg_rgb)) };
    // SAFETY: Creates initial flat control background brush.
    let ctrl_bg_brush = unsafe { CreateSolidBrush(COLORREF(pal.control_bg_rgb)) };
    let tooltip = TooltipPopup::create(hwnd, pal, font_small);
    let theme_fade = ThemeFadeOverlay::create(hwnd);
    dropdowns.set_searchable(ID_KEY_COMBO, true);

    let mut state = Box::new(AppWindowState {
        controller,
        main_hwnd: hwnd,
        profile_cb,
        list_hwnd,
        action_name_edit,
        kb_key_label,
        key_combo,
        key_mode_label,
        key_mode_btn,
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
        drag_end_x_label,
        drag_end_x_edit,
        drag_end_y_label,
        drag_end_y_edit,
        drag_dur_label,
        drag_dur_edit,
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
        btn_dup,
        btn_up,
        btn_down,
        btn_remove,
        btn_add,
        btn_update,
        btn_toggle_action,
        btn_test_action,
        btn_start,
        btn_stop,
        mode_btn,
        mode_hint_hwnd,
        seq_repeat_label,
        seq_repeat_btn,
        seq_count_label,
        seq_count_edit,
        seq_apply_btn,
        sched_rec_label,
        sched_rec_btn,
        sched_time_label,
        sched_time_edit,
        sched_date_label,
        sched_date_edit,
        sched_days_label,
        sched_days_edit,
        sched_apply_btn,
        type_btn,
        when_btn,
        btn_new_prof,
        btn_prof_more,
        btn_target_app,
        btn_pixel_cond,
        btn_hotkeys,
        btn_toggle_sidebar,
        btn_cap_min,
        btn_cap_max,
        btn_cap_close,
        breadcrumb_hwnd,
        profiles_hdr_hwnd,
        guards_hdr_hwnd,
        actions_hdr_hwnd,
        inspector_hdr_hwnd,
        activity_hdr_hwnd,
        type_label_hwnd,
        name_label_hwnd,
        when_label_hwnd,
        hold_label_hwnd,
        countdown_label_hwnd,
        max_runs_label_hwnd,
        max_dur_label_hwnd,
        stats_hwnd,
        theme_btn_hwnd,
        btn_settings,
        guard_target_label,
        guard_pixel_label,
        guard_hotkey_label,
        sidebar_statics,
        panel_statics,
        muted_statics,
        edit_hwnds,
        focused_edit: None,
        dropdowns,
        tooltip,
        theme_fade,
        running_indicator: RunningIndicatorOverlay::default(),
        restore_cursor_checked: false,
        immediate_first_checked: false,
        restore_knob_t: 0.0,
        restore_knob_from: 0.0,
        restore_anim_start: None,
        immediate_knob_t: 0.0,
        immediate_knob_from: 0.0,
        immediate_anim_start: None,
        sidebar_open: true,
        sidebar_cur_w: SIDEBAR_W,
        sidebar_anim_from: SIDEBAR_W,
        sidebar_anim_to: SIDEBAR_W,
        sidebar_anim_start: None,
        font_regular,
        font_semibold,
        font_small,
        font_mono,
        log_visible: true,
        allow_exit: false,
        last_actions: Vec::new(),
        last_profiles: Vec::new(),
        pending_hotkey_profile_id: None,
        last_phase: None,
        last_picked_target: None,
        last_synced_mode: None,
        theme: initial_theme,
        sidebar_brush,
        card_brush,
        border_brush,
        bg_brush,
        ctrl_bg_brush,
        tray,
        hotkey_thread,
        session_guard,
        keep_awake: KeepAwakeGuard::new(),
    });
    layout_workspace(hwnd, &state);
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

    // SAFETY: Shows the main window and forces a complete atomic initial paint of the
    // main chrome and every child control so zero uninitialized desktop pixels ever bleed through.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }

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
