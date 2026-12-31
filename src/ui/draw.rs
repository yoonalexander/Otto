//! Native Win32 + GDI+ anti-aliased flat workspace renderer & components.
//!
//! Implements Otto's Antigravity-inspired flat monochromatic chrome: integrated
//! title bar, 1px hairline split panes, neutral buttons, icon tooltips, pill
//! toggle switches, custom dropdown triggers, recessed input wells, and DWM
//! rounded window corners. Every GDI/GDI+ handle is freed before returning.

use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL, DWMWINDOWATTRIBUTE, DwmFlush,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, ClientToScreen,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateSolidBrush, DIB_RGB_COLORS,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FillRect, GdiFlush, GetDC, GetMonitorInfoW,
    GetTextExtentPoint32W, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SRCCOPY,
    ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, ValidateRect,
};
use windows::Win32::Graphics::GdiPlus::{
    DashCapFlat, FillModeAlternate, GdipAddPathArc, GdipAddPathBezier, GdipAddPathEllipse,
    GdipAddPathLine, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDrawEllipse, GdipDrawLine, GdipDrawPath, GdipFillEllipse, GdipFillPath,
    GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipStartPathFigure, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics,
    GpPath, GpPen, GpSolidFill, LineCapRound, LineJoinRound, PixelOffsetModeHighQuality,
    SmoothingModeAntiAlias, Status, UnitPixel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DefWindowProcW,
    DestroyWindow, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetParent, GetPropW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HTTRANSPARENT, HWND_TOPMOST, IsIconic,
    IsWindowVisible, IsZoomed, LWA_ALPHA, PostMessageW, RegisterClassExW, RemovePropW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
    SetPropW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_APP, WM_CHAR, WM_COMMAND,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT,
    WNDCLASSEXW, WNDPROC, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR};

use crate::automation::control::Phase;
use crate::display::RgbColor;

use super::model::{ThemePalette, rgb};

pub const ODT_BUTTON: u32 = 4;
pub const ODT_STATIC: u32 = 5;

pub const ODS_SELECTED: u32 = 0x0001;
pub const ODS_DISABLED: u32 = 0x0004;
pub const ODS_FOCUS: u32 = 0x0010;

pub const SS_OWNERDRAW: u32 = 0x0000_000D;
pub const WM_MOUSELEAVE: u32 = 0x02A3;

/// Posted to parent when hovering a subclassed button so the parent can display a tooltip.
/// `wparam` = button HWND as usize.
pub const WM_TOOLTIP_HOVER: u32 = WM_APP + 6;
/// Posted to parent when leaving or clicking a subclassed button.
pub const WM_TOOLTIP_LEAVE: u32 = WM_APP + 7;

pub const TITLEBAR_H: i32 = 36;
pub const SIDEBAR_W: i32 = 204;
pub const WS_INSET: i32 = 8;
pub const TOOLBAR_H: i32 = 38;
pub const MODE_STRIP_H: i32 = 34;
pub const PANE_HDR_H: i32 = 34;
pub const ACTIVITY_HDR_H: i32 = 30;
pub const STATUSBAR_H: i32 = 26;
pub const CAPTION_BTN_W: i32 = 28;
pub const CAPTION_BTN_H: i32 = 26;
pub const CAPTION_BTN_GAP: i32 = 4;
/// Total right-side title-bar cluster width (Settings + Theme + Min + Max + Close + right margin).
pub const TITLEBAR_RIGHT_CLUSTER_W: i32 = CAPTION_BTN_W * 5 + CAPTION_BTN_GAP * 4 + 12;

/// Computed dynamic flat-workspace coordinates derived from current client size
/// and animated sidebar width (`0..=SIDEBAR_W`).
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceMetrics {
    pub client_w: i32,
    pub client_h: i32,
    pub sidebar_w: i32,
    pub ws_x: i32,
    pub ws_right: i32,
    pub ws_bottom: i32,
    pub ws_w: i32,
    pub toolbar_y: i32,
    pub mode_strip_y: i32,
    pub panes_top: i32,
    pub panes_bottom: i32,
    pub split_x: i32,
    pub activity_top: i32,
    pub statusbar_y: i32,
    pub pixel_swatch_rect: RECT,
}

impl WorkspaceMetrics {
    pub fn compute(client_w: i32, client_h: i32, sidebar_cur_w: i32, log_visible: bool) -> Self {
        let sidebar_w = sidebar_cur_w.clamp(0, SIDEBAR_W);
        let ws_x = sidebar_w.max(WS_INSET);
        let ws_right = (client_w - WS_INSET).max(ws_x + 400);
        let ws_bottom = (client_h - WS_INSET).max(TITLEBAR_H + 260);
        let ws_w = ws_right - ws_x;
        let toolbar_y = TITLEBAR_H;
        let mode_strip_y = toolbar_y + TOOLBAR_H;
        let panes_top = mode_strip_y + MODE_STRIP_H;
        let statusbar_y = (ws_bottom - STATUSBAR_H).max(panes_top + 120);
        let activity_h = if log_visible { 144 } else { ACTIVITY_HDR_H };
        let activity_top = (statusbar_y - activity_h).max(panes_top + 180);
        let panes_bottom = activity_top;
        // Inspector gets ~48% of workspace width (min 370px, max 450px).
        let inspector_w = ((ws_w * 48) / 100).clamp(370, 450);
        let split_x = (ws_right - inspector_w).max(ws_x + 220);
        let pixel_swatch_rect = RECT {
            left: 16,
            top: 394,
            right: 28,
            bottom: 406,
        };
        Self {
            client_w,
            client_h,
            sidebar_w,
            ws_x,
            ws_right,
            ws_bottom,
            ws_w,
            toolbar_y,
            mode_strip_y,
            panes_top,
            panes_bottom,
            split_x,
            activity_top,
            statusbar_y,
            pixel_swatch_rect,
        }
    }
}

/// RAII guard for GDI+ process lifetime (`GdiplusStartup` / `GdiplusShutdown`).
pub struct GdiPlusGuard {
    token: usize,
    active: bool,
}

impl GdiPlusGuard {
    pub fn start() -> Self {
        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: BOOL(0),
            SuppressExternalCodecs: BOOL(0),
        };
        // SAFETY: Standard GDI+ v1 initialization with valid stack input and output token pointer.
        let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
        Self {
            token,
            active: status == Status(0),
        }
    }
}

impl Drop for GdiPlusGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: Matches a successful `GdiplusStartup` call on the same process.
            unsafe { GdiplusShutdown(self.token) };
            self.active = false;
        }
    }
}

/// Converts a Win32 `COLORREF` (`0x00BBGGRR`) + alpha to GDI+ `ARGB` (`0xAARRGGBB`).
pub const fn colorref_to_argb(c: u32, alpha: u8) -> u32 {
    let r = c & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = (c >> 16) & 0xFF;
    ((alpha as u32) << 24) | (r << 16) | (g << 8) | b
}

/// Win32 ABI-compatible `DRAWITEMSTRUCT` (`winuser.h`).
#[repr(C)]
pub struct DrawItemStruct {
    pub ctl_type: u32,
    pub ctl_id: u32,
    pub item_id: u32,
    pub item_action: u32,
    pub item_state: u32,
    pub hwnd_item: HWND,
    pub hdc: HDC,
    pub rc_item: RECT,
    pub item_data: usize,
}

/// Geometric vector icon for integrated title-bar caption buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Renders a crisp anti-aliased GDI+ vector caption button (Minimize, Maximize, Restore, Close)
/// with rounded hover pills, double-buffered for zero flicker.
pub fn draw_caption_icon_button(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    icon: CaptionIcon,
    hovered: bool,
) {
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    let is_close = matches!(icon, CaptionIcon::Close);
    let fill = if is_close && (hovered || pressed) {
        if pressed {
            rgb(0xA6, 0x24, 0x17)
        } else {
            rgb(0xC4, 0x2B, 0x1C)
        }
    } else if pressed {
        pal.control_pressed_rgb
    } else if hovered {
        pal.control_hover_rgb
    } else {
        pal.sidebar_bg_rgb
    };
    let fg = if is_close && (hovered || pressed) {
        rgb(0xFF, 0xFF, 0xFF)
    } else if hovered || pressed {
        pal.fg_rgb
    } else {
        pal.muted_fg_rgb
    };

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, pal.sidebar_bg_rgb);
        if fill != pal.sidebar_bg_rgb {
            draw_rounded_box(hdc, rc, 6.0, fill, None);
        }

        let cx = (rc.left + rc.right) as f32 * 0.5;
        let cy = (rc.top + rc.bottom) as f32 * 0.5;

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        // SAFETY: Creates GDI+ graphics + rounded pen over offscreen `hdc`, draws vector icon,
        // and deletes every allocated GDI+ path/brush/pen/graphics before returning.
        unsafe {
            if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
                return;
            }
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(colorref_to_argb(fg, 0xFF), 1.3, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
                let _ = GdipSetPenLineJoin(pen, LineJoinRound);
                match icon {
                    CaptionIcon::Minimize => {
                        let _ = GdipDrawLine(g, pen, cx - 5.0, cy, cx + 5.0, cy);
                    }
                    CaptionIcon::Maximize => {
                        let path = create_rounded_path(cx - 4.75, cy - 4.75, 9.5, 9.5, 1.6);
                        if !path.is_null() {
                            let _ = GdipDrawPath(g, pen, path);
                            let _ = GdipDeletePath(path);
                        }
                    }
                    CaptionIcon::Restore => {
                        // Back rounded square offset (+2px, -2px) behind front square.
                        let fx = cx - 5.0;
                        let fy = cy - 3.0;
                        let back = create_rounded_path(fx + 2.0, fy - 2.0, 8.0, 8.0, 1.5);
                        if !back.is_null() {
                            let _ = GdipDrawPath(g, pen, back);
                            let _ = GdipDeletePath(back);
                        }
                        // Front rounded square filled with button background to occlude back lines cleanly.
                        let front = create_rounded_path(fx, fy, 8.0, 8.0, 1.5);
                        if !front.is_null() {
                            let mut bg_brush: *mut GpSolidFill = std::ptr::null_mut();
                            if GdipCreateSolidFill(colorref_to_argb(fill, 0xFF), &mut bg_brush)
                                == Status(0)
                                && !bg_brush.is_null()
                            {
                                let _ = GdipFillPath(g, bg_brush.cast::<GpBrush>(), front);
                                let _ = GdipDeleteBrush(bg_brush.cast::<GpBrush>());
                            }
                            let _ = GdipDrawPath(g, pen, front);
                            let _ = GdipDeletePath(front);
                        }
                    }
                    CaptionIcon::Close => {
                        let _ = GdipDrawLine(g, pen, cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5);
                        let _ = GdipDrawLine(g, pen, cx + 4.5, cy - 4.5, cx - 4.5, cy + 4.5);
                    }
                }
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeleteGraphics(g);
        }
    });
}

/// Visual hierarchy variant for owner-drawn flat buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    GhostLeft,
    Danger,
    Caption,
    CaptionClose,
}

pub fn utf16_vec(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Updates only the DWM immersive dark-mode attribute without re-sending corner preference.
pub fn set_dwm_dark_mode(hwnd: HWND, dark: bool) {
    let val: i32 = i32::from(dark);
    let ptr = (&raw const val).cast();
    let size = std::mem::size_of::<i32>() as u32;
    // SAFETY: `hwnd` is a valid top-level window and `val` is a stack `BOOL`/`i32`.
    let res = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) };
    if res.is_err() {
        // SAFETY: Legacy Win10 attribute ID 19 with identical `i32` payload.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(19), ptr, size) };
    }
}

/// Enables dark/light DWM attributes AND Win11 rounded window corners.
pub fn apply_dwm_dark_mode(hwnd: HWND, dark: bool) {
    set_dwm_dark_mode(hwnd, dark);
    let corner = DWMWCP_ROUND;
    // SAFETY: Requests Win11 rounded outer window corners (ignored gracefully on Win10).
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        )
    };
}

const PROP_ORIG_PROC: [u16; 13] = [
    b'O' as u16,
    b't' as u16,
    b't' as u16,
    b'o' as u16,
    b'O' as u16,
    b'r' as u16,
    b'i' as u16,
    b'g' as u16,
    b'P' as u16,
    b'r' as u16,
    b'o' as u16,
    b'c' as u16,
    0,
];

const PROP_HOVER: [u16; 10] = [
    b'O' as u16,
    b't' as u16,
    b't' as u16,
    b'o' as u16,
    b'H' as u16,
    b'o' as u16,
    b'v' as u16,
    b'e' as u16,
    b'r' as u16,
    0,
];

/// Subclasses an owner-draw button/dropdown/toggle for lightweight `WM_MOUSEMOVE` / `WM_MOUSELEAVE` hover state.
pub fn install_button_hover(btn: HWND) {
    if btn.0.is_null() {
        return;
    }
    // SAFETY: Replaces the child control's WNDPROC on the UI thread and stores the previous
    // procedure pointer in a window property removed on `WM_NCDESTROY`.
    unsafe {
        let prev = SetWindowLongPtrW(btn, GWLP_WNDPROC, hover_button_proc as *const () as isize);
        if prev != 0 {
            let _ = SetPropW(
                btn,
                PCWSTR(PROP_ORIG_PROC.as_ptr()),
                Some(HANDLE(prev as *mut _)),
            );
        }
    }
}

/// Returns `true` while the pointer is hovering over a subclassed control.
pub fn is_button_hovered(btn: HWND) -> bool {
    // SAFETY: Reads the boolean hover flag property from a valid child HWND.
    let h = unsafe { GetPropW(btn, PCWSTR(PROP_HOVER.as_ptr())) };
    !h.0.is_null()
}

unsafe extern "system" fn hover_button_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads the original WNDPROC stored by `install_button_hover`.
    let orig_raw = unsafe { GetPropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr())) }.0 as usize;
    let orig: WNDPROC = if orig_raw != 0 {
        // SAFETY: `orig_raw` was returned by `SetWindowLongPtrW(GWLP_WNDPROC)` for this control.
        Some(unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(orig_raw)
        })
    } else {
        None
    };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            if !is_button_hovered(hwnd) {
                // SAFETY: Marks hovered, registers one-shot `TME_LEAVE`, and notifies parent for tooltips.
                unsafe {
                    let _ = SetPropW(
                        hwnd,
                        PCWSTR(PROP_HOVER.as_ptr()),
                        Some(HANDLE(std::ptr::dangling_mut())),
                    );
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    if let Ok(parent) = GetParent(hwnd) {
                        let _ = PostMessageW(
                            Some(parent),
                            WM_TOOLTIP_HOVER,
                            WPARAM(hwnd.0 as usize),
                            LPARAM(0),
                        );
                    }
                }
            }
        }
        WM_MOUSELEAVE | WM_LBUTTONDOWN => {
            if msg == WM_MOUSELEAVE {
                // SAFETY: Clears hover flag and repaints control cleanly.
                unsafe {
                    let _ = RemovePropW(hwnd, PCWSTR(PROP_HOVER.as_ptr()));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            // SAFETY: Dismisses any active tooltip on leave or click.
            if let Ok(parent) = unsafe { GetParent(hwnd) } {
                let _ = unsafe {
                    PostMessageW(
                        Some(parent),
                        WM_TOOLTIP_LEAVE,
                        WPARAM(hwnd.0 as usize),
                        LPARAM(0),
                    )
                };
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Removes our window properties before window destruction.
            unsafe {
                let _ = RemovePropW(hwnd, PCWSTR(PROP_HOVER.as_ptr()));
                let _ = RemovePropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr()));
            }
        }
        _ => {}
    }

    // SAFETY: Forwards message to the original control WNDPROC.
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

const PROP_DLG_CONFIRM: [u16; 14] = [
    b'O' as u16,
    b't' as u16,
    b't' as u16,
    b'o' as u16,
    b'D' as u16,
    b'l' as u16,
    b'g' as u16,
    b'C' as u16,
    b'o' as u16,
    b'n' as u16,
    b'f' as u16,
    b'r' as u16,
    b'm' as u16,
    0,
];
const PROP_DLG_CANCEL: [u16; 13] = [
    b'O' as u16,
    b't' as u16,
    b't' as u16,
    b'o' as u16,
    b'D' as u16,
    b'l' as u16,
    b'g' as u16,
    b'C' as u16,
    b'a' as u16,
    b'n' as u16,
    b'c' as u16,
    b'l' as u16,
    0,
];

/// Subclasses a single-line dialog `EDIT` control so pressing `Enter` posts `confirm_id`
/// and pressing `Esc` posts `cancel_id` to its parent dialog without Windows' ding beep.
pub fn install_dialog_edit_keys(edit: HWND, confirm_id: usize, cancel_id: usize) {
    if edit.0.is_null() {
        return;
    }
    // SAFETY: Subclasses child EDIT on the UI thread; original proc and props cleaned on `WM_NCDESTROY`.
    unsafe {
        let prev = SetWindowLongPtrW(
            edit,
            GWLP_WNDPROC,
            dialog_edit_keys_proc as *const () as isize,
        );
        if prev != 0 {
            let _ = SetPropW(
                edit,
                PCWSTR(PROP_ORIG_PROC.as_ptr()),
                Some(HANDLE(prev as *mut _)),
            );
            let _ = SetPropW(
                edit,
                PCWSTR(PROP_DLG_CONFIRM.as_ptr()),
                Some(HANDLE(std::ptr::without_provenance_mut(confirm_id))),
            );
            let _ = SetPropW(
                edit,
                PCWSTR(PROP_DLG_CANCEL.as_ptr()),
                Some(HANDLE(std::ptr::without_provenance_mut(cancel_id))),
            );
        }
    }
}

unsafe extern "system" fn dialog_edit_keys_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads original WNDPROC stored by `install_dialog_edit_keys`.
    let orig_raw = unsafe { GetPropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr())) }.0 as usize;
    let orig: WNDPROC = if orig_raw != 0 {
        // SAFETY: `orig_raw` was returned by `SetWindowLongPtrW(GWLP_WNDPROC)` for this EDIT.
        Some(unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(orig_raw)
        })
    } else {
        None
    };

    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
                let prop = if vk == VK_RETURN.0 {
                    PROP_DLG_CONFIRM.as_ptr()
                } else {
                    PROP_DLG_CANCEL.as_ptr()
                };
                // SAFETY: Reads command ID property stored on this EDIT control.
                let cmd_id = unsafe { GetPropW(hwnd, PCWSTR(prop)) }.0 as usize;
                // SAFETY: Queries parent dialog HWND; posts `WM_COMMAND` only when non-zero/valid.
                if cmd_id != 0
                    && let Ok(parent) = unsafe { GetParent(hwnd) }
                {
                    // SAFETY: `parent` was returned by `GetParent(hwnd)` and receives a plain `WM_COMMAND`.
                    let _ = unsafe {
                        PostMessageW(Some(parent), WM_COMMAND, WPARAM(cmd_id), LPARAM(0))
                    };
                }
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            // Suppress Windows' single-line EDIT ding beep on Enter / Escape.
            if wparam.0 == 0x0D || wparam.0 == 0x1B {
                return LRESULT(0);
            }
        }
        WM_NCDESTROY => {
            // SAFETY: Removes our window properties before destruction.
            unsafe {
                let _ = RemovePropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr()));
                let _ = RemovePropW(hwnd, PCWSTR(PROP_DLG_CONFIRM.as_ptr()));
                let _ = RemovePropW(hwnd, PCWSTR(PROP_DLG_CANCEL.as_ptr()));
            }
        }
        _ => {}
    }

    // SAFETY: Forwards message to original EDIT WNDPROC.
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

/// Draws a crisp flat monochromatic toggle chip (used for Hotkey modifier toggles like Ctrl/Shift/Alt/Win).
pub fn draw_chip_toggle(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    active: bool,
    bg_rgb: u32,
    font: HFONT,
    hovered: bool,
) {
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    let disabled = (dis.item_state & ODS_DISABLED) != 0;

    let (fill, border, text_rgb) = if disabled {
        (
            pal.control_bg_rgb,
            Some(pal.border_rgb),
            pal.disabled_fg_rgb,
        )
    } else if active {
        let fill = if pressed || hovered {
            pal.accent_hover_rgb
        } else {
            pal.fg_rgb
        };
        (fill, None, pal.bg_rgb)
    } else {
        let fill = if pressed || hovered {
            pal.control_hover_rgb
        } else {
            pal.control_bg_rgb
        };
        let fg = if hovered {
            pal.fg_rgb
        } else {
            pal.muted_fg_rgb
        };
        (fill, Some(pal.control_border_rgb), fg)
    };

    let mut buf = [0u16; 64];
    // SAFETY: Reads label text of valid owner-draw chip HWND.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, bg_rgb);
        draw_rounded_box(hdc, rc, 5.0, fill, border);
        if len > 0 {
            let mut text_rc = rc;
            // SAFETY: Draws centered chip label in selected font and restores previous font.
            unsafe {
                let old_font = SelectObject(hdc, HGDIOBJ(font.0));
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(text_rgb));
                let _ = DrawTextW(
                    hdc,
                    &mut buf[..len],
                    &mut text_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let _ = SelectObject(hdc, old_font);
            }
        }
    });
}

/// Executes `draw_fn` into an offscreen compatible memory DC and atomically blits it
/// to `hdc` at `rc` so GDI+ owner-draw controls never tear or flash mid-frame.
fn with_double_buffer(hdc: HDC, rc: RECT, draw_fn: impl FnOnce(HDC, RECT)) {
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);
    let local_rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    // SAFETY: Creates compatible memory DC and bitmap sized to `rc`, draws into `mem_dc`,
    // blits to `hdc`, then restores previous bitmap and deletes both temporary GDI objects.
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc));
        if mem_dc.0.is_null() {
            draw_fn(hdc, rc);
            return;
        }
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        if bmp.0.is_null() {
            let _ = DeleteDC(mem_dc);
            draw_fn(hdc, rc);
            return;
        }
        let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));
        draw_fn(mem_dc, local_rc);
        let _ = BitBlt(hdc, rc.left, rc.top, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
    }
}

/// Suppresses default `WM_ERASEBKGND` on an owner-drawn static control (e.g. `status_hwnd`)
/// so it never flashes before `WM_DRAWITEM` paints.
pub fn install_no_erase(ctrl: HWND) {
    if ctrl.0.is_null() {
        return;
    }
    // SAFETY: Subclasses child static on UI thread; original proc restored and prop removed on `WM_NCDESTROY`.
    unsafe {
        let prev = SetWindowLongPtrW(ctrl, GWLP_WNDPROC, no_erase_proc as *const () as isize);
        if prev != 0 {
            let _ = SetPropW(
                ctrl,
                PCWSTR(PROP_ORIG_PROC.as_ptr()),
                Some(HANDLE(prev as *mut _)),
            );
        }
    }
}

unsafe extern "system" fn no_erase_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads original WNDPROC stored by `install_no_erase`.
    let orig_raw = unsafe { GetPropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr())) }.0 as usize;
    let orig: WNDPROC = if orig_raw != 0 {
        // SAFETY: `orig_raw` was returned by `SetWindowLongPtrW(GWLP_WNDPROC)` for this control.
        Some(unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(orig_raw)
        })
    } else {
        None
    };
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Removes our window property before destruction.
        let _ = unsafe { RemovePropW(hwnd, PCWSTR(PROP_ORIG_PROC.as_ptr())) };
    }
    // SAFETY: Forwards message to original static WNDPROC.
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

/// Fills a rectangle with a single solid color without leaking the temporary brush.
pub fn fill_solid_rect(hdc: HDC, rect: RECT, fill_rgb: u32) {
    // SAFETY: Creates temporary solid brush, fills `rect`, and immediately deletes it.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(fill_rgb));
        let _ = FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

/// Builds a smooth GDI+ rounded-rectangle `GpPath` (caller must call `GdipDeletePath`).
unsafe fn create_rounded_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    // SAFETY: Caller guarantees GDI+ is initialized and frees the returned `GpPath`.
    if unsafe { GdipCreatePath(FillModeAlternate, &mut path) } != Status(0) || path.is_null() {
        return std::ptr::null_mut();
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.5);
    let d = r * 2.0;
    // SAFETY: `path` is a valid non-null `GpPath`.
    unsafe {
        let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        let _ = GdipClosePathFigure(path);
    }
    path
}

/// Draws a rounded rectangle onto an existing anti-aliased GDI+ `GpGraphics` context.
unsafe fn draw_rounded_box_on(
    g: *mut GpGraphics,
    rect: RECT,
    radius: f32,
    fill_rgb: u32,
    border_rgb: Option<u32>,
) {
    let w = (rect.right - rect.left) as f32;
    let h = (rect.bottom - rect.top) as f32;
    if w <= 1.0 || h <= 1.0 || g.is_null() {
        return;
    }
    let inset = if border_rgb.is_some() { 0.5 } else { 0.0 };
    let x = rect.left as f32 + inset;
    let y = rect.top as f32 + inset;
    let rw = (w - inset * 2.0 - 0.5).max(1.0);
    let rh = (h - inset * 2.0 - 0.5).max(1.0);

    // SAFETY: Caller supplies a valid `GpGraphics`; path, brush, and pen are freed before returning.
    unsafe {
        let path = create_rounded_path(x, y, rw, rh, radius);
        if !path.is_null() {
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill(colorref_to_argb(fill_rgb, 0xFF), &mut brush) == Status(0)
                && !brush.is_null()
            {
                let _ = GdipFillPath(g, brush.cast::<GpBrush>(), path);
                let _ = GdipDeleteBrush(brush.cast::<GpBrush>());
            }
            if let Some(b_rgb) = border_rgb {
                let mut pen: *mut GpPen = std::ptr::null_mut();
                if GdipCreatePen1(colorref_to_argb(b_rgb, 0xFF), 1.0, UnitPixel, &mut pen)
                    == Status(0)
                    && !pen.is_null()
                {
                    let _ = GdipDrawPath(g, pen, path);
                    let _ = GdipDeletePen(pen);
                }
            }
            let _ = GdipDeletePath(path);
        }
    }
}

/// Draws a silky anti-aliased rounded rectangle using GDI+ `SmoothingModeAntiAlias`.
pub fn draw_rounded_box(hdc: HDC, rect: RECT, radius: f32, fill_rgb: u32, border_rgb: Option<u32>) {
    let w = (rect.right - rect.left) as f32;
    let h = (rect.bottom - rect.top) as f32;
    if w <= 1.0 || h <= 1.0 {
        return;
    }

    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics over valid `hdc`, draws path, deletes graphics handle.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        draw_rounded_box_on(g, rect, radius, fill_rgb, border_rgb);
        let _ = GdipDeleteGraphics(g);
    }
}

/// Draws a silky anti-aliased filled circle centered at `(cx, cy)` with radius `r`.
pub fn draw_filled_circle(hdc: HDC, cx: f32, cy: f32, r: f32, fill_rgb: u32) {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics + solid brush over valid `hdc`, draws ellipse, deletes both.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(colorref_to_argb(fill_rgb, 0xFF), &mut brush) == Status(0)
            && !brush.is_null()
        {
            let _ = GdipFillEllipse(g, brush.cast::<GpBrush>(), cx - r, cy - r, r * 2.0, r * 2.0);
            let _ = GdipDeleteBrush(brush.cast::<GpBrush>());
        }
        let _ = GdipDeleteGraphics(g);
    }
}

/// Draws a crisp anti-aliased downward chevron (`⌄`) for custom dropdown fields.
pub fn draw_chevron_down(hdc: HDC, cx: f32, cy: f32, half_w: f32, color_rgb: u32) {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics + rounded pen over valid `hdc`, draws 2 lines, deletes both.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(colorref_to_argb(color_rgb, 0xFF), 1.4, UnitPixel, &mut pen) == Status(0)
            && !pen.is_null()
        {
            let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            let _ = GdipSetPenLineJoin(pen, LineJoinRound);
            let top_y = cy - half_w * 0.45;
            let bot_y = cy + half_w * 0.55;
            let _ = GdipDrawLine(g, pen, cx - half_w, top_y, cx, bot_y);
            let _ = GdipDrawLine(g, pen, cx, bot_y, cx + half_w, top_y);
            let _ = GdipDeletePen(pen);
        }
        let _ = GdipDeleteGraphics(g);
    }
}

/// Draws a crisp anti-aliased checkmark for active dropdown items.
pub fn draw_checkmark(hdc: HDC, cx: f32, cy: f32, color_rgb: u32) {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics + rounded pen over valid `hdc`, draws checkmark, deletes both.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(colorref_to_argb(color_rgb, 0xFF), 1.5, UnitPixel, &mut pen) == Status(0)
            && !pen.is_null()
        {
            let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            let _ = GdipSetPenLineJoin(pen, LineJoinRound);
            let _ = GdipDrawLine(g, pen, cx - 4.0, cy + 0.5, cx - 1.2, cy + 3.2);
            let _ = GdipDrawLine(g, pen, cx - 1.2, cy + 3.2, cx + 4.2, cy - 3.0);
            let _ = GdipDeletePen(pen);
        }
        let _ = GdipDeleteGraphics(g);
    }
}

/// Draws a crisp anti-aliased magnifying glass icon for searchable dropdown headers.
pub fn draw_search_icon(hdc: HDC, cx: f32, cy: f32, color_rgb: u32) {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics + rounded pen over valid `hdc`, draws lens + handle, deletes both.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(colorref_to_argb(color_rgb, 0xFF), 1.3, UnitPixel, &mut pen) == Status(0)
            && !pen.is_null()
        {
            let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            let r = 3.8_f32;
            let lx = cx - 1.0;
            let ly = cy - 1.0;
            let _ = GdipDrawEllipse(g, pen, lx - r, ly - r, r * 2.0, r * 2.0);
            let _ = GdipDrawLine(g, pen, lx + 2.7, ly + 2.7, lx + 5.6, ly + 5.6);
            let _ = GdipDeletePen(pen);
        }
        let _ = GdipDeleteGraphics(g);
    }
}

/// Paints a smooth flat `5px`-radius recessed input well around a borderless `EDIT` control.
/// Borderless/ultra-subtle at rest; crisp focus accent ring when focused.
pub fn paint_edit_well(hdc: HDC, edit_rect: RECT, pal: &ThemePalette, focused: bool) {
    let well = RECT {
        left: edit_rect.left - 6,
        top: edit_rect.top - 4,
        right: edit_rect.right + 6,
        bottom: edit_rect.bottom + 4,
    };
    let border = if focused {
        Some(pal.accent_rgb)
    } else {
        Some(pal.control_border_rgb)
    };
    draw_rounded_box(hdc, well, 5.0, pal.control_bg_rgb, border);
}

/// Renders Otto's bare monochromatic vector logo directly from `assets/otto-icon-compact.svg`
/// (`viewBox="0 0 512 512"`, `fill-rule="evenodd"`) using anti-aliased GDI+ paths with zero box.
pub fn draw_otto_logo(hdc: HDC, x: f32, y: f32, size: f32, color_rgb: u32) {
    if size <= 1.0 {
        return;
    }
    let scale = size / 512.0;
    let tx = |px: f32| x + px * scale;
    let ty = |py: f32| y + py * scale;

    type Pt = (f32, f32);

    // Outer scalloped 15-point gear contour: alternating Q(ctrl, end) and L(end).
    const OUTER_START: Pt = (246.67, 21.74);
    const OUTER_QL: &[(Pt, Pt, Pt)] = &[
        ((256.00, 12.59), (265.33, 21.74), (290.13, 56.74)),
        ((296.17, 67.03), (305.86, 60.09), (342.76, 38.20)),
        ((355.00, 33.63), (359.80, 45.79), (368.22, 87.85)),
        ((369.55, 99.71), (381.24, 97.31), (423.85, 92.32)),
        ((436.89, 93.13), (436.33, 106.18), (426.91, 148.04)),
        ((423.31, 159.41), (434.96, 161.97), (475.91, 174.74)),
        ((487.50, 180.78), (481.67, 192.48), (456.05, 226.89)),
        ((448.13, 235.81), (457.73, 242.88), (489.95, 271.21)),
        ((498.08, 281.44), (488.00, 289.76), (450.60, 310.77)),
        ((439.73, 315.70), (445.63, 326.07), (463.54, 365.05)),
        ((466.80, 377.71), (454.21, 381.21), (411.49, 385.19)),
        ((399.57, 385.27), (400.73, 397.14), (401.24, 440.04)),
        ((399.07, 452.92), (386.15, 451.00), (345.51, 437.26)),
        ((334.58, 432.49), (330.81, 443.81), (313.83, 483.20)),
        ((306.61, 494.09), (295.58, 487.08), (264.04, 458.00)),
        ((256.00, 449.19), (247.96, 458.00), (216.42, 487.08)),
        ((205.39, 494.09), (198.17, 483.20), (181.19, 443.81)),
        ((177.42, 432.49), (166.49, 437.26), (125.85, 451.00)),
        ((112.93, 452.92), (110.76, 440.04), (111.27, 397.14)),
        ((112.43, 385.27), (100.51, 385.19), (57.79, 381.21)),
        ((45.20, 377.71), (48.46, 365.05), (66.37, 326.07)),
        ((72.27, 315.70), (61.40, 310.77), (24.00, 289.76)),
        ((13.92, 281.44), (22.05, 271.21), (54.27, 242.88)),
        ((63.87, 235.81), (55.95, 226.89), (30.33, 192.48)),
        ((24.50, 180.78), (36.09, 174.74), (77.04, 161.97)),
        ((88.69, 159.41), (85.09, 148.04), (75.67, 106.18)),
        ((75.11, 93.13), (88.15, 92.32), (130.76, 97.31)),
        ((142.45, 99.71), (143.78, 87.85), (152.20, 45.79)),
        ((157.00, 33.63), (169.24, 38.20), (206.14, 60.09)),
    ];
    const OUTER_LAST_Q: (Pt, Pt) = ((215.83, 67.03), (221.87, 56.74));

    // Inner 5-lobed cutout: each lobe has C, Q, C, and a CCW circular arc (r = 143.96 @ 256,256).
    const INNER_START: Pt = (304.05, 120.30);
    const INNER_LOBES: &[[Pt; 9]] = &[
        [
            (290.71, 115.57),
            (274.62, 129.93),
            (264.51, 140.08),
            (256.00, 149.21),
            (247.49, 140.08),
            (237.38, 129.93),
            (221.29, 115.57),
            (207.95, 120.30),
            (141.79, 168.36),
        ],
        [
            (133.17, 179.60),
            (141.85, 199.34),
            (148.39, 212.08),
            (154.44, 223.00),
            (143.13, 228.28),
            (130.34, 234.75),
            (111.72, 245.61),
            (112.09, 259.77),
            (137.36, 337.54),
        ],
        [
            (145.38, 349.21),
            (166.83, 347.05),
            (180.98, 344.78),
            (193.23, 342.39),
            (194.75, 354.78),
            (196.96, 368.94),
            (201.54, 390.01),
            (215.11, 394.03),
            (296.89, 394.03),
        ],
        [
            (310.46, 390.01),
            (315.04, 368.94),
            (317.25, 354.78),
            (318.77, 342.39),
            (331.02, 344.78),
            (345.17, 347.05),
            (366.62, 349.21),
            (374.64, 337.54),
            (399.91, 259.77),
        ],
        [
            (400.28, 245.61),
            (381.66, 234.75),
            (368.87, 228.28),
            (357.56, 223.00),
            (363.61, 212.08),
            (370.15, 199.34),
            (378.83, 179.60),
            (370.21, 168.36),
            (304.05, 120.30),
        ],
    ];

    // Five circular dot cutouts (r = 20.65).
    const DOTS: &[(f32, f32)] = &[
        (256.00, 95.52),
        (408.63, 206.41),
        (350.33, 385.83),
        (161.67, 385.83),
        (103.37, 206.41),
    ];

    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics, path, and solid brush over valid `hdc`, draws, and deletes all.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);

        let mut path: *mut GpPath = std::ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) == Status(0) && !path.is_null() {
            let add_quad = |path: *mut GpPath,
                            (sx, sy): (f32, f32),
                            (qx, qy): (f32, f32),
                            (ex, ey): (f32, f32)| {
                let c1x = sx + (2.0 / 3.0) * (qx - sx);
                let c1y = sy + (2.0 / 3.0) * (qy - sy);
                let c2x = ex + (2.0 / 3.0) * (qx - ex);
                let c2y = ey + (2.0 / 3.0) * (qy - ey);
                let _ = GdipAddPathBezier(
                    path,
                    tx(sx),
                    ty(sy),
                    tx(c1x),
                    ty(c1y),
                    tx(c2x),
                    ty(c2y),
                    tx(ex),
                    ty(ey),
                );
            };

            // 1. Outer scalloped gear contour
            let _ = GdipStartPathFigure(path);
            let mut cur = OUTER_START;
            for &(q_ctrl, q_end, l_end) in OUTER_QL {
                add_quad(path, cur, q_ctrl, q_end);
                let _ = GdipAddPathLine(path, tx(q_end.0), ty(q_end.1), tx(l_end.0), ty(l_end.1));
                cur = l_end;
            }
            add_quad(path, cur, OUTER_LAST_Q.0, OUTER_LAST_Q.1);
            let _ = GdipClosePathFigure(path);

            // 2. Inner 5-lobed star cutout
            let _ = GdipStartPathFigure(path);
            let mut icur = INNER_START;
            let arc_cx = 256.0_f32;
            let arc_cy = 256.0_f32;
            let arc_r = 143.96_f32;
            let arc_x = tx(arc_cx - arc_r);
            let arc_y = ty(arc_cy - arc_r);
            let arc_d = 2.0 * arc_r * scale;
            for &[c1a, c1b, c1e, q_ctrl, q_end, c2a, c2b, c2e, arc_end] in INNER_LOBES {
                let _ = GdipAddPathBezier(
                    path,
                    tx(icur.0),
                    ty(icur.1),
                    tx(c1a.0),
                    ty(c1a.1),
                    tx(c1b.0),
                    ty(c1b.1),
                    tx(c1e.0),
                    ty(c1e.1),
                );
                add_quad(path, c1e, q_ctrl, q_end);
                let _ = GdipAddPathBezier(
                    path,
                    tx(q_end.0),
                    ty(q_end.1),
                    tx(c2a.0),
                    ty(c2a.1),
                    tx(c2b.0),
                    ty(c2b.1),
                    tx(c2e.0),
                    ty(c2e.1),
                );
                let start_deg = (c2e.1 - arc_cy).atan2(c2e.0 - arc_cx).to_degrees();
                let end_deg = (arc_end.1 - arc_cy).atan2(arc_end.0 - arc_cx).to_degrees();
                let mut sweep_deg = end_deg - start_deg;
                while sweep_deg > 0.0 {
                    sweep_deg -= 360.0;
                }
                while sweep_deg <= -360.0 {
                    sweep_deg += 360.0;
                }
                let _ = GdipAddPathArc(path, arc_x, arc_y, arc_d, arc_d, start_deg, sweep_deg);
                icur = arc_end;
            }
            let _ = GdipClosePathFigure(path);

            // 3. Five circular dot cutouts
            let dot_r = 20.65_f32;
            let dot_d = 2.0 * dot_r * scale;
            for &(dcx, dcy) in DOTS {
                let _ = GdipAddPathEllipse(path, tx(dcx - dot_r), ty(dcy - dot_r), dot_d, dot_d);
            }

            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill(colorref_to_argb(color_rgb, 0xFF), &mut brush) == Status(0)
                && !brush.is_null()
            {
                let _ = GdipFillPath(g, brush.cast::<GpBrush>(), path);
                let _ = GdipDeleteBrush(brush.cast::<GpBrush>());
            }
            let _ = GdipDeletePath(path);
        }
        let _ = GdipDeleteGraphics(g);
    }
}

/// Paints the flat Antigravity-inspired split-pane workspace:
/// - Outer `#131313` (dark) / `#F2F2F2` (light) chrome frame wrapping all four sides
/// - Floating workspace sheet with smooth 10px anti-aliased rounded corners + 1px hairline border
/// - Bare monochromatic vector Otto logo in the top-left of the title bar
/// - Flat 1px `#242424` split dividers, recessed input wells, and compact RGB swatch.
#[allow(clippy::too_many_arguments)]
pub fn paint_workspace_chrome(
    main_hwnd: HWND,
    hdc: HDC,
    m: WorkspaceMetrics,
    pal: &ThemePalette,
    pixel_color: Option<RgbColor>,
    log_visible: bool,
    edit_hwnds: &[HWND],
    focused_edit: Option<HWND>,
) {
    // 1. Full outer chrome frame (`#131313` dark / `#F2F2F2` light) wrapping all four sides.
    fill_solid_rect(
        hdc,
        RECT {
            left: 0,
            top: 0,
            right: m.client_w,
            bottom: m.client_h,
        },
        pal.sidebar_bg_rgb,
    );

    // Bare monochromatic vector Otto logo in top-left of title bar (20x20, vertically centered).
    draw_otto_logo(hdc, 11.0, 8.0, 20.0, pal.fg_rgb);

    // Compact 12x12 live Pixel Color RGB swatch inside sidebar Guards section.
    if m.sidebar_w >= SIDEBAR_W - 24 {
        match pixel_color {
            Some(c) => {
                draw_rounded_box(
                    hdc,
                    m.pixel_swatch_rect,
                    3.0,
                    rgb(c.r, c.g, c.b),
                    Some(pal.fg_rgb),
                );
            }
            None => {
                draw_rounded_box(
                    hdc,
                    m.pixel_swatch_rect,
                    3.0,
                    pal.control_bg_rgb,
                    Some(pal.control_border_rgb),
                );
            }
        }
    }

    // 2. Floating main workspace sheet with all four corners smoothly rounded (`radius = 10px`).
    let ws_rect = RECT {
        left: m.ws_x,
        top: TITLEBAR_H,
        right: m.ws_right,
        bottom: m.ws_bottom,
    };
    draw_rounded_box(hdc, ws_rect, 10.0, pal.bg_rgb, Some(pal.border_rgb));

    let inner_left = m.ws_x + 1;
    let inner_right = m.ws_right - 1;

    // 1px hairline under Workspace Toolbar
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_left,
            top: m.mode_strip_y - 1,
            right: inner_right,
            bottom: m.mode_strip_y,
        },
        pal.border_rgb,
    );
    // 1px hairline under Contextual Mode Strip
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_left,
            top: m.panes_top - 1,
            right: inner_right,
            bottom: m.panes_top,
        },
        pal.border_rgb,
    );
    // 1px vertical hairline splitting Actions pane and Action Settings inspector
    fill_solid_rect(
        hdc,
        RECT {
            left: m.split_x,
            top: m.panes_top,
            right: m.split_x + 1,
            bottom: m.panes_bottom,
        },
        pal.border_rgb,
    );

    // 3. Docked Bottom Activity Panel (`activity_top..statusbar_y`) inset inside sheet border
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_left,
            top: m.activity_top + 1,
            right: inner_right,
            bottom: m.statusbar_y,
        },
        pal.card_bg_rgb,
    );
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_left,
            top: m.activity_top,
            right: inner_right,
            bottom: m.activity_top + 1,
        },
        pal.border_rgb,
    );
    if log_visible {
        fill_solid_rect(
            hdc,
            RECT {
                left: inner_left,
                top: m.activity_top + ACTIVITY_HDR_H,
                right: inner_right,
                bottom: m.activity_top + ACTIVITY_HDR_H + 1,
            },
            pal.border_rgb,
        );
    }

    // 4. Compact Bottom Status Bar divider (shares sheet's smoothly rounded bottom corners)
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_left,
            top: m.statusbar_y,
            right: inner_right,
            bottom: m.statusbar_y + 1,
        },
        pal.border_rgb,
    );

    // 5. Flat 5px-radius recessed input wells around all visible EDIT controls
    // Share a single GDI+ graphics context across all visible wells to minimize paint overhead.
    let mut well_g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates one GDI+ graphics context over `hdc`, draws all visible edit wells,
    // and deletes it before returning.
    unsafe {
        let has_g = GdipCreateFromHDC(hdc, &mut well_g) == Status(0) && !well_g.is_null();
        if has_g {
            let _ = GdipSetSmoothingMode(well_g, SmoothingModeAntiAlias);
        }
        for &edit in edit_hwnds {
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
                let _ = ScreenToClient(main_hwnd, &mut tl);
                let _ = ScreenToClient(main_hwnd, &mut br);
                let well = RECT {
                    left: tl.x - 6,
                    top: tl.y - 4,
                    right: br.x + 6,
                    bottom: br.y + 4,
                };
                let border = if focused_edit == Some(edit) {
                    Some(pal.accent_rgb)
                } else {
                    Some(pal.control_border_rgb)
                };
                if has_g {
                    draw_rounded_box_on(well_g, well, 5.0, pal.control_bg_rgb, border);
                } else {
                    paint_edit_well(
                        hdc,
                        RECT {
                            left: tl.x,
                            top: tl.y,
                            right: br.x,
                            bottom: br.y,
                        },
                        pal,
                        focused_edit == Some(edit),
                    );
                }
            }
        }
        if has_g {
            let _ = GdipDeleteGraphics(well_g);
        }
    }
}

/// Draws a crisp anti-aliased Sun (when in Dark mode) or Moon (when in Light mode)
/// Draws a subtle anti-aliased Settings gear icon button matching the title-bar icon style.
pub fn draw_gear_icon_button(dis: &DrawItemStruct, pal: &ThemePalette, hovered: bool) {
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, pal.sidebar_bg_rgb);
        if pressed {
            draw_rounded_box(hdc, rc, 6.0, pal.control_pressed_rgb, None);
        } else if hovered {
            draw_rounded_box(hdc, rc, 6.0, pal.control_hover_rgb, None);
        }
        let color = if hovered || pressed {
            pal.fg_rgb
        } else {
            pal.muted_fg_rgb
        };
        let cx = (rc.left + rc.right) as f32 * 0.5;
        let cy = (rc.top + rc.bottom) as f32 * 0.5;

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        // SAFETY: Draws anti-aliased gear icon via GDI+ and deletes all handles.
        unsafe {
            if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
                return;
            }
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(colorref_to_argb(color, 0xFF), 1.4, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
                let _ = GdipDrawEllipse(g, pen, cx - 2.4, cy - 2.4, 4.8, 4.8);
                let _ = GdipDrawEllipse(g, pen, cx - 4.7, cy - 4.7, 9.4, 9.4);
                for i in 0..8 {
                    let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                    let (sa, ca) = angle.sin_cos();
                    let _ = GdipDrawLine(
                        g,
                        pen,
                        cx + ca * 4.7,
                        cy + sa * 4.7,
                        cx + ca * 6.4,
                        cy + sa * 6.4,
                    );
                }
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeleteGraphics(g);
        }
    });
}

/// theme toggle icon button matching the title-bar icon style.
pub fn draw_theme_icon_button(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    is_dark: bool,
    hovered: bool,
) {
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, pal.sidebar_bg_rgb);
        if pressed {
            draw_rounded_box(hdc, rc, 6.0, pal.control_pressed_rgb, None);
        } else if hovered {
            draw_rounded_box(hdc, rc, 6.0, pal.control_hover_rgb, None);
        }
        let color = if hovered || pressed {
            pal.fg_rgb
        } else {
            pal.muted_fg_rgb
        };
        let cx = (rc.left + rc.right) as f32 * 0.5;
        let cy = (rc.top + rc.bottom) as f32 * 0.5;

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        // SAFETY: Draws anti-aliased Sun or Moon icon via GDI+ and deletes all handles.
        unsafe {
            if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
                return;
            }
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(colorref_to_argb(color, 0xFF), 1.4, UnitPixel, &mut pen) == Status(0)
                && !pen.is_null()
            {
                let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
                if is_dark {
                    let _ = GdipDrawEllipse(g, pen, cx - 3.2, cy - 3.2, 6.4, 6.4);
                    for i in 0..8 {
                        let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                        let (sa, ca) = angle.sin_cos();
                        let _ = GdipDrawLine(
                            g,
                            pen,
                            cx + ca * 5.0,
                            cy + sa * 5.0,
                            cx + ca * 6.8,
                            cy + sa * 6.8,
                        );
                    }
                } else {
                    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
                    if GdipCreateSolidFill(colorref_to_argb(color, 0xFF), &mut brush) == Status(0)
                        && !brush.is_null()
                    {
                        let _ = GdipFillEllipse(
                            g,
                            brush.cast::<GpBrush>(),
                            cx - 5.5,
                            cy - 5.5,
                            11.0,
                            11.0,
                        );
                        let _ = GdipDeleteBrush(brush.cast::<GpBrush>());
                    }
                    let cut_bg = if pressed {
                        pal.control_pressed_rgb
                    } else if hovered {
                        pal.control_hover_rgb
                    } else {
                        pal.sidebar_bg_rgb
                    };
                    let mut cut_brush: *mut GpSolidFill = std::ptr::null_mut();
                    if GdipCreateSolidFill(colorref_to_argb(cut_bg, 0xFF), &mut cut_brush)
                        == Status(0)
                        && !cut_brush.is_null()
                    {
                        let _ = GdipFillEllipse(
                            g,
                            cut_brush.cast::<GpBrush>(),
                            cx - 2.2,
                            cy - 6.8,
                            9.4,
                            9.4,
                        );
                        let _ = GdipDeleteBrush(cut_brush.cast::<GpBrush>());
                    }
                }
                let _ = GdipDeletePen(pen);
            }
            let _ = GdipDeleteGraphics(g);
        }
    });
}

/// Renders an owner-drawn flat button (`BS_OWNERDRAW`) matching the Antigravity neutral aesthetic.
pub fn draw_owner_button(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    variant: ButtonVariant,
    parent_bg_rgb: u32,
    hovered: bool,
    font: HFONT,
) {
    let disabled = (dis.item_state & ODS_DISABLED) != 0;
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    let focused = (dis.item_state & ODS_FOCUS) != 0;

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, parent_bg_rgb);

        if matches!(
            variant,
            ButtonVariant::Caption | ButtonVariant::CaptionClose
        ) {
            let is_close = matches!(variant, ButtonVariant::CaptionClose);
            let fill = if is_close && (hovered || pressed) {
                if pressed {
                    rgb(0xA6, 0x24, 0x17)
                } else {
                    rgb(0xC4, 0x2B, 0x1C)
                }
            } else if pressed {
                pal.control_pressed_rgb
            } else if hovered {
                pal.control_hover_rgb
            } else {
                parent_bg_rgb
            };
            let fg = if is_close && (hovered || pressed) {
                rgb(0xFF, 0xFF, 0xFF)
            } else if hovered {
                pal.fg_rgb
            } else {
                pal.muted_fg_rgb
            };
            if fill != parent_bg_rgb {
                draw_rounded_box(hdc, rc, 6.0, fill, None);
            }
            let mut buf = [0u16; 16];
            // SAFETY: Reads caption glyph into a stack buffer.
            let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
            let clamped = len.min(buf.len());
            let mut tr = rc;
            // SAFETY: Draws centered caption glyph and restores font.
            unsafe {
                let old_font = SelectObject(hdc, HGDIOBJ(font.0));
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(fg));
                let _ = DrawTextW(
                    hdc,
                    &mut buf[..clamped],
                    &mut tr,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let _ = SelectObject(hdc, old_font);
            }
            return;
        }

        let (fill_rgb, border_rgb, text_rgb) = if disabled {
            (
                if matches!(variant, ButtonVariant::Ghost | ButtonVariant::GhostLeft) {
                    parent_bg_rgb
                } else {
                    pal.control_bg_rgb
                },
                None,
                pal.disabled_fg_rgb,
            )
        } else {
            match variant {
                ButtonVariant::Primary => {
                    let fill = if pressed {
                        pal.primary_btn_pressed_rgb
                    } else if hovered {
                        pal.primary_btn_hover_rgb
                    } else {
                        pal.primary_btn_bg_rgb
                    };
                    let border = if focused { Some(pal.accent_rgb) } else { None };
                    (fill, border, pal.primary_btn_fg_rgb)
                }
                ButtonVariant::Secondary => {
                    let fill = if pressed {
                        pal.control_pressed_rgb
                    } else if hovered {
                        pal.control_hover_rgb
                    } else {
                        pal.control_bg_rgb
                    };
                    let border = if focused {
                        Some(pal.accent_rgb)
                    } else {
                        Some(pal.control_border_rgb)
                    };
                    (fill, border, pal.fg_rgb)
                }
                ButtonVariant::Ghost | ButtonVariant::GhostLeft => {
                    let fill = if pressed {
                        pal.control_pressed_rgb
                    } else if hovered {
                        pal.control_hover_rgb
                    } else {
                        parent_bg_rgb
                    };
                    let fg = if hovered || pressed {
                        pal.fg_rgb
                    } else {
                        pal.muted_fg_rgb
                    };
                    (fill, None, fg)
                }
                ButtonVariant::Danger => {
                    let fill = if pressed {
                        pal.danger_pressed_rgb
                    } else if hovered {
                        pal.danger_hover_rgb
                    } else {
                        pal.danger_bg_rgb
                    };
                    let border = if focused {
                        Some(pal.danger_fg_rgb)
                    } else {
                        Some(pal.danger_border_rgb)
                    };
                    (fill, border, pal.danger_fg_rgb)
                }
                ButtonVariant::Caption | ButtonVariant::CaptionClose => unreachable!(),
            }
        };

        if fill_rgb != parent_bg_rgb || border_rgb.is_some() {
            draw_rounded_box(hdc, rc, 5.0, fill_rgb, border_rgb);
        }

        let mut buf = [0u16; 128];
        // SAFETY: Reads button caption into a stack UTF-16 buffer.
        let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
        let clamped = len.min(buf.len());
        let (align, mut text_rect) = if matches!(variant, ButtonVariant::GhostLeft) {
            (
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                RECT {
                    left: rc.left + 10,
                    top: rc.top,
                    right: rc.right - 8,
                    bottom: rc.bottom,
                },
            )
        } else {
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX, rc)
        };

        // SAFETY: Selects font, sets transparent text mode, draws caption, restores font.
        unsafe {
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(text_rgb));
            let _ = DrawTextW(hdc, &mut buf[..clamped], &mut text_rect, align);
            let _ = SelectObject(hdc, old_font);
        }
    });
}

/// Renders a sleek anti-aliased pill toggle switch (`32x18` track + smooth sliding circular knob + label).
/// `knob_t` is in `0.0..=1.0` (`0.0` = OFF left, `1.0` = ON right) for smooth ease-out sliding.
pub fn draw_toggle_switch(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    parent_bg_rgb: u32,
    knob_t: f32,
    hovered: bool,
    font: HFONT,
) {
    let t = knob_t.clamp(0.0, 1.0);
    let checked = t >= 0.5;
    let focused = (dis.item_state & ODS_FOCUS) != 0;

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, parent_bg_rgb);

        let cy = (rc.top + rc.bottom) / 2;
        let track = RECT {
            left: rc.left + 1,
            top: cy - 9,
            right: rc.left + 33,
            bottom: cy + 9,
        };
        let track_fill = if checked {
            if hovered {
                pal.accent_hover_rgb
            } else {
                pal.accent_rgb
            }
        } else if hovered {
            pal.control_hover_rgb
        } else {
            pal.control_bg_rgb
        };
        let track_border = if focused {
            Some(pal.fg_rgb)
        } else if checked {
            None
        } else {
            Some(pal.control_border_rgb)
        };
        draw_rounded_box(hdc, track, 9.0, track_fill, track_border);

        let left_cx = track.left as f32 + 9.0;
        let right_cx = track.right as f32 - 9.0;
        let knob_cx = left_cx + (right_cx - left_cx) * t;
        let knob_rgb = if checked {
            pal.accent_fg_rgb
        } else {
            pal.fg_rgb
        };
        draw_filled_circle(hdc, knob_cx, cy as f32, 6.0, knob_rgb);

        let mut buf = [0u16; 96];
        // SAFETY: Reads toggle label text into a stack UTF-16 buffer.
        let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
        let clamped = len.min(buf.len());
        let mut text_rect = RECT {
            left: track.right + 8,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        };

        // SAFETY: Draws toggle label beside the pill track and restores font.
        unsafe {
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(pal.fg_rgb));
            let _ = DrawTextW(
                hdc,
                &mut buf[..clamped],
                &mut text_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(hdc, old_font);
        }
    });
}

/// Renders a custom flat `5px`-radius dropdown trigger field with smooth anti-aliased chevron.
pub fn draw_dropdown_field(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    parent_bg_rgb: u32,
    selected_text: &str,
    hovered: bool,
    open: bool,
    font: HFONT,
) {
    let focused = (dis.item_state & ODS_FOCUS) != 0;
    let pressed = (dis.item_state & ODS_SELECTED) != 0;

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, parent_bg_rgb);

        let fill_rgb = if open || pressed {
            pal.control_pressed_rgb
        } else if hovered {
            pal.control_hover_rgb
        } else {
            pal.control_bg_rgb
        };
        let border_rgb = if open || focused {
            Some(pal.accent_rgb)
        } else {
            Some(pal.control_border_rgb)
        };
        draw_rounded_box(hdc, rc, 5.0, fill_rgb, border_rgb);

        let mut text_w = utf16_vec(selected_text);
        let mut text_rect = RECT {
            left: rc.left + 9,
            top: rc.top,
            right: rc.right - 22,
            bottom: rc.bottom,
        };

        // SAFETY: Draws selected dropdown label with transparent background and restores font.
        unsafe {
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(pal.fg_rgb));
            let _ = DrawTextW(
                hdc,
                &mut text_w,
                &mut text_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let _ = SelectObject(hdc, old_font);
        }

        let chev_cx = rc.right as f32 - 12.0;
        let chev_cy = (rc.top + rc.bottom) as f32 * 0.5;
        let chev_rgb = if open {
            pal.accent_rgb
        } else {
            pal.muted_fg_rgb
        };
        draw_chevron_down(hdc, chev_cx, chev_cy, 3.4, chev_rgb);
    });
}

/// Renders the flat workspace toolbar status indicator (`● Idle`, `● Running`, `● Paused`, `● Fault`)
/// without any enclosing pill box, double-buffered for zero flicker.
pub fn draw_status_indicator(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    phase: Option<Phase>,
    font: HFONT,
) {
    let mut buf = [0u16; 160];
    // SAFETY: Reads status label text from the static control into a stack buffer.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
    let text = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let is_error = text.contains("[ERROR]") || text.contains("[FAULT]");

    let (dot_rgb, text_rgb, clean_label) = if is_error || phase == Some(Phase::Faulted) {
        let msg = text.strip_prefix("Status: ").unwrap_or(&text);
        (pal.error_dot_rgb, pal.danger_fg_rgb, msg.to_string())
    } else {
        match phase {
            Some(Phase::Running) => (pal.success_dot_rgb, pal.fg_rgb, "Running".to_string()),
            Some(Phase::Paused) => (pal.warn_dot_rgb, pal.fg_rgb, "Paused".to_string()),
            Some(Phase::Stopping) => (
                pal.warn_dot_rgb,
                pal.muted_fg_rgb,
                "Stopping...".to_string(),
            ),
            _ => (pal.idle_dot_rgb, pal.muted_fg_rgb, "Idle".to_string()),
        }
    };

    with_double_buffer(dis.hdc, dis.rc_item, |hdc, rc| {
        fill_solid_rect(hdc, rc, pal.bg_rgb);
        let cy = (rc.top + rc.bottom) as f32 * 0.5;
        draw_filled_circle(hdc, rc.left as f32 + 5.0, cy, 3.5, dot_rgb);

        let mut display_w = utf16_vec(&clean_label);
        let mut text_rect = RECT {
            left: rc.left + 15,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        };

        // SAFETY: Draws flat status text beside the dot and restores font.
        unsafe {
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(text_rgb));
            let _ = DrawTextW(
                hdc,
                &mut display_w,
                &mut text_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let _ = SelectObject(hdc, old_font);
        }
    });
}

// =============================================================================
// Lightweight Theme-Matched Tooltip Popup (for icon-only toolbar buttons)
// =============================================================================

struct TipState {
    text: String,
    pal: ThemePalette,
    font: HFONT,
}

/// Manages a single reusable borderless tooltip window owned by the main window.
pub struct TooltipPopup {
    hwnd: HWND,
}

impl TooltipPopup {
    pub fn create(owner: HWND, pal: ThemePalette, font: HFONT) -> Self {
        // SAFETY: Queries module handle for tooltip class registration.
        let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
            return Self {
                hwnd: HWND::default(),
            };
        };
        let hinstance = HINSTANCE(hmodule.0);
        let cls: Vec<u16> = "OttoHoverTip"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(tip_wnd_proc),
            hInstance: hinstance,
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Registers tooltip window class (harmless if already registered).
        let _ = unsafe { RegisterClassExW(&wc) };

        let empty: [u16; 1] = [0];
        // SAFETY: Creates hidden non-activating popup tooltip window owned by `owner`.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WS_POPUP,
                0,
                0,
                10,
                10,
                Some(owner),
                None,
                Some(hinstance),
                None,
            )
        }
        .unwrap_or_default();

        if !hwnd.0.is_null() {
            let corner = DWMWCP_ROUNDSMALL;
            // SAFETY: Applies crisp Win11 small rounded corners to tooltip.
            let _ = unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corner).cast(),
                    std::mem::size_of_val(&corner) as u32,
                )
            };
            let state = Box::new(TipState {
                text: String::new(),
                pal,
                font,
            });
            // SAFETY: Stores owned `Box<TipState>` in `GWLP_USERDATA`; reclaimed in `WM_NCDESTROY`.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            }
        }
        Self { hwnd }
    }

    pub fn show_for(&self, anchor: HWND, text: &str, pal: ThemePalette, font: HFONT) {
        if self.hwnd.0.is_null() {
            return;
        }
        let mut ar = RECT::default();
        // SAFETY: Reads anchor button screen rectangle.
        if unsafe { GetWindowRect(anchor, &mut ar) }.is_err() {
            return;
        }
        // SAFETY: Updates tooltip state on UI thread.
        let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *mut TipState;
        if let Some(st) = unsafe { ptr.as_mut() } {
            st.text = text.to_string();
            st.pal = pal;
            st.font = font;
        }
        let w = (text.len() as i32 * 6 + 18).clamp(52, 220);
        let h = 24;
        let x = ((ar.left + ar.right) / 2 - w / 2).max(4);
        let y = ar.bottom + 6;
        // SAFETY: Positions and shows tooltip without stealing keyboard focus.
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn hide(&self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: Hides tooltip window cleanly.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys tooltip window and triggers `WM_NCDESTROY` cleanup.
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
        }
    }
}

unsafe extern "system" fn tip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Pairs `BeginPaint` with `EndPaint`.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rect = RECT::default();
            // SAFETY: Reads tooltip client bounds.
            let _ = unsafe { GetClientRect(hwnd, &mut rect) };
            // SAFETY: Reads tooltip state pointer.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TipState;
            if let Some(st) = unsafe { ptr.as_ref() } {
                fill_solid_rect(hdc, rect, st.pal.control_bg_rgb);
                draw_rounded_box(
                    hdc,
                    rect,
                    5.0,
                    st.pal.control_bg_rgb,
                    Some(st.pal.control_border_rgb),
                );
                let mut tw = utf16_vec(&st.text);
                let mut tr = rect;
                // SAFETY: Draws centered tooltip text and restores font.
                unsafe {
                    let old_font = SelectObject(hdc, HGDIOBJ(st.font.0));
                    SetBkMode(hdc, TRANSPARENT);
                    SetTextColor(hdc, COLORREF(st.pal.fg_rgb));
                    let _ = DrawTextW(
                        hdc,
                        &mut tw,
                        &mut tr,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    let _ = SelectObject(hdc, old_font);
                }
            }
            // SAFETY: Completes paint cycle.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims owned `Box<TipState>`.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut TipState;
            if !ptr.is_null() {
                // SAFETY: `ptr` came from `Box::into_raw` in `TooltipPopup::create`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// =============================================================================
// Smooth Dual-DIB Composited Cross-Fade Overlay (for Light <-> Dark Theme Switch)
// =============================================================================

const THEME_FADE_SECS: f32 = 0.15;
const THEME_FADE_INITIAL_KICK: f32 = 0.08;

/// RAII wrapper around a top-down 32-bit BGRA `DIBSection` and compatible memory DC.
struct DibSurface {
    dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl DibSurface {
    fn new(ref_dc: HDC, w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        // SAFETY: Creates a compatible memory DC and top-down 32bpp DIBSection;
        // cleans up both on any early failure, and `Drop` restores/deletes them cleanly.
        unsafe {
            let dc = CreateCompatibleDC(Some(ref_dc));
            if dc.0.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(ref_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            if bmp.0.is_null() || bits.is_null() {
                if !bmp.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                }
                let _ = DeleteDC(dc);
                return None;
            }
            let old_bmp = SelectObject(dc, HGDIOBJ(bmp.0));
            Some(Self {
                dc,
                bmp,
                old_bmp,
                bits: bits.cast::<u32>(),
                w,
                h,
            })
        }
    }

    fn pixel_len(&self) -> usize {
        (self.w as usize).saturating_mul(self.h as usize)
    }

    fn pixels(&self) -> &[u32] {
        // SAFETY: `self.bits` points to `w * h` contiguous `u32` BGRA pixels owned by `self.bmp`.
        unsafe { std::slice::from_raw_parts(self.bits, self.pixel_len()) }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: `self.bits` points to `w * h` contiguous `u32` BGRA pixels uniquely borrowed here.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.pixel_len()) }
    }

    fn copy_from(&mut self, src: &Self) {
        if self.w == src.w && self.h == src.h {
            self.pixels_mut().copy_from_slice(src.pixels());
        }
    }

    fn capture_client(&mut self, owner: HWND) -> bool {
        // SAFETY: Flushes pending GDI calls, acquires `owner`'s client DC, copies the fully
        // rendered window surface into `self.dc`, flushes, and releases `src_dc`.
        unsafe {
            let _ = GdiFlush();
            let src_dc = GetDC(Some(owner));
            if src_dc.0.is_null() {
                return false;
            }
            let ok = BitBlt(self.dc, 0, 0, self.w, self.h, Some(src_dc), 0, 0, SRCCOPY).is_ok();
            let _ = GdiFlush();
            let _ = ReleaseDC(Some(owner), src_dc);
            ok
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: Restores previous bitmap, deletes DIBSection, and deletes memory DC.
        unsafe {
            if !self.dc.0.is_null() {
                let _ = SelectObject(self.dc, self.old_bmp);
                if !self.bmp.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(self.bmp.0));
                }
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

/// Computes quadratic ease-out fixed-point blend weight (`0..=256`) for normalized progress `t`.
fn fade_ease_weight(t: f32) -> u32 {
    let clamped = t.clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - clamped) * (1.0 - clamped);
    (ease * 256.0).round().clamp(0.0, 256.0) as u32
}

/// Branchless SWAR linear interpolation (`weight_256` in `0..=256`) across 32bpp BGRA slices.
/// Forces alpha to `0xFF` on every pixel and never overflows `u32`.
fn blend_dib_surfaces(from: &[u32], to: &[u32], out: &mut [u32], weight_256: u32) {
    let w = weight_256.min(256);
    let inv = 256 - w;
    for ((&a, &b), dst) in from.iter().zip(to.iter()).zip(out.iter_mut()) {
        let rb = ((a & 0x00FF_00FF) * inv + (b & 0x00FF_00FF) * w + 0x0080_0080) >> 8;
        let g = ((a & 0x0000_FF00) * inv + (b & 0x0000_FF00) * w + 0x0000_8000) >> 8;
        *dst = 0xFF00_0000 | (rb & 0x00FF_00FF) | (g & 0x0000_FF00);
    }
}

struct FadeOverlayState {
    from: Option<DibSurface>,
    to: Option<DibSurface>,
    blend: Option<DibSurface>,
}

impl FadeOverlayState {
    fn dims(&self) -> Option<(i32, i32)> {
        self.blend.as_ref().map(|b| (b.w, b.h))
    }

    fn ensure_surfaces(&mut self, ref_dc: HDC, w: i32, h: i32) -> bool {
        if self.dims() == Some((w, h)) && self.from.is_some() && self.to.is_some() {
            return true;
        }
        self.clear();
        let Some(from) = DibSurface::new(ref_dc, w, h) else {
            return false;
        };
        let Some(to) = DibSurface::new(ref_dc, w, h) else {
            return false;
        };
        let Some(blend) = DibSurface::new(ref_dc, w, h) else {
            return false;
        };
        self.from = Some(from);
        self.to = Some(to);
        self.blend = Some(blend);
        true
    }

    fn clear(&mut self) {
        self.from = None;
        self.to = None;
        self.blend = None;
    }
}

/// Persistent, click-through dual-DIB cross-fade overlay owned by the main window.
///
/// Reuses a single hidden `WS_EX_LAYERED` popup window (with DWM show/hide transitions disabled)
/// so theme switches incur zero window creation/destruction overhead, never expose mid-repaint
/// parent/child tearing, and seamlessly reverse from the exact blended frame on rapid clicks.
pub struct ThemeFadeOverlay {
    hwnd: HWND,
    active: bool,
    start: std::time::Instant,
    last_zoomed: Option<bool>,
}

impl ThemeFadeOverlay {
    /// Creates the reusable hidden overlay window owned by `owner`.
    pub fn create(owner: HWND) -> Self {
        let now = std::time::Instant::now();
        // SAFETY: Queries module handle for overlay window class registration.
        let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
            return Self {
                hwnd: HWND::default(),
                active: false,
                start: now,
                last_zoomed: None,
            };
        };
        let hinstance = HINSTANCE(hmodule.0);
        let cls: Vec<u16> = "OttoThemeFadeOverlay"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(fade_overlay_proc),
            hInstance: hinstance,
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Registers overlay window class (harmless if already registered).
        let _ = unsafe { RegisterClassExW(&wc) };

        let empty: [u16; 1] = [0];
        // SAFETY: Creates hidden click-through layered popup owned by `owner`.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls.as_ptr()),
                PCWSTR(empty.as_ptr()),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                1,
                1,
                Some(owner),
                None,
                Some(hinstance),
                None,
            )
        }
        .unwrap_or_default();

        if !hwnd.0.is_null() {
            let disable_transitions: i32 = 1;
            let corner = DWMWCP_ROUND;
            let state = Box::new(FadeOverlayState {
                from: None,
                to: None,
                blend: None,
            });
            // SAFETY: Disables Win11 DWM popup open/close fade animations, matches rounded corners,
            // keeps constant opaque alpha=255 (cross-fade happens in our 32bpp DIB), and stores
            // owned `Box<FadeOverlayState>` reclaimed in `WM_NCDESTROY`.
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&raw const disable_transitions).cast(),
                    std::mem::size_of_val(&disable_transitions) as u32,
                );
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corner).cast(),
                    std::mem::size_of_val(&corner) as u32,
                );
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            }
        }

        Self {
            hwnd,
            active: false,
            start: now,
            last_zoomed: Some(false),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    fn state_mut(&mut self) -> Option<&mut FadeOverlayState> {
        if self.hwnd.0.is_null() {
            return None;
        }
        // SAFETY: `GWLP_USERDATA` holds our `Box<FadeOverlayState>` on the UI thread until `WM_NCDESTROY`.
        let ptr = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *mut FadeOverlayState;
        // SAFETY: Valid single-threaded UI-thread access while `self.hwnd` is alive.
        unsafe { ptr.as_mut() }
    }

    fn present_blend(overlay_hwnd: HWND, blend: &DibSurface) {
        // SAFETY: Pairs `GetDC` with `ReleaseDC`, blits pre-composited `blend` DIB into `overlay_hwnd`,
        // validates client rect to avoid redundant `WM_PAINT`, and flushes GDI.
        unsafe {
            let dst_dc = GetDC(Some(overlay_hwnd));
            if !dst_dc.0.is_null() {
                let _ = BitBlt(
                    dst_dc,
                    0,
                    0,
                    blend.w,
                    blend.h,
                    Some(blend.dc),
                    0,
                    0,
                    SRCCOPY,
                );
                let _ = ReleaseDC(Some(overlay_hwnd), dst_dc);
                let _ = ValidateRect(Some(overlay_hwnd), None);
                let _ = GdiFlush();
            }
        }
    }

    /// Captures the currently visible frame and covers `owner` with the opaque overlay before
    /// `owner` repaints to the new theme.
    ///
    /// - When idle: captures `owner`'s settled pixels, shows the overlay, and calls `DwmFlush()`
    ///   once so DWM locks the opaque cover onto screen before `owner` starts repainting.
    /// - When already animating (rapid click): copies the exact current blended frame into `from`
    ///   while keeping the overlay continuously opaque (zero `DwmFlush`, zero tearing, zero jump).
    pub fn prepare_transition(&mut self, owner: HWND) -> bool {
        if self.hwnd.0.is_null() {
            return false;
        }
        // SAFETY: Queries visibility and minimized state of `owner`.
        if !unsafe { IsWindowVisible(owner) }.as_bool() || unsafe { IsIconic(owner) }.as_bool() {
            self.finish();
            return false;
        }
        let mut rect = RECT::default();
        // SAFETY: Reads client bounds of `owner`.
        if unsafe { GetClientRect(owner, &mut rect) }.is_err() {
            self.finish();
            return false;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            self.finish();
            return false;
        }
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: Converts `(0, 0)` client origin to screen coordinates.
        if !unsafe { ClientToScreen(owner, &mut origin) }.as_bool() {
            self.finish();
            return false;
        }

        // SAFETY: Queries maximized state so overlay corners match `owner` (square when maximized).
        let zoomed = unsafe { IsZoomed(owner) }.as_bool();
        if self.last_zoomed != Some(zoomed) {
            let corner = if zoomed {
                DWMWCP_DONOTROUND
            } else {
                DWMWCP_ROUND
            };
            // SAFETY: Updates Win11 corner preference on `self.hwnd` only when zoom state changed.
            let _ = unsafe {
                DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corner).cast(),
                    std::mem::size_of_val(&corner) as u32,
                )
            };
            self.last_zoomed = Some(zoomed);
        }

        let overlay_hwnd = self.hwnd;
        let was_active = self.active;
        let Some(st) = self.state_mut() else {
            return false;
        };

        if was_active && st.dims() == Some((w, h)) {
            // Rapid click mid-fade: promote the exact currently displayed blended frame to `from`.
            // Overlay is already opaque and composited on screen covering `owner`.
            if let (Some(from), Some(blend)) = (st.from.as_mut(), st.blend.as_ref()) {
                from.copy_from(blend);
                return true;
            }
        }

        // SAFETY: Acquires `owner` DC solely as a format reference for `CreateDIBSection`.
        let allocated = unsafe {
            let ref_dc = GetDC(Some(owner));
            if ref_dc.0.is_null() {
                false
            } else {
                let ok = st.ensure_surfaces(ref_dc, w, h);
                let _ = ReleaseDC(Some(owner), ref_dc);
                ok
            }
        };
        if !allocated {
            self.finish();
            return false;
        }

        let Some(from) = st.from.as_mut() else {
            self.finish();
            return false;
        };
        if !from.capture_client(owner) {
            self.finish();
            return false;
        }
        if let Some(blend) = st.blend.as_mut() {
            blend.copy_from(from);
            // SAFETY: Positions and shows the click-through opaque overlay directly over `owner`
            // (which stays directly above `owner` in Z-order because `owner` owns `overlay_hwnd`),
            // blits the old-theme snapshot, and flushes one DWM frame so `owner` is guaranteed
            // covered before its repaint begins.
            unsafe {
                let _ = SetWindowPos(
                    overlay_hwnd,
                    None,
                    origin.x,
                    origin.y,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            Self::present_blend(overlay_hwnd, blend);
            // SAFETY: Waits for DWM to present the opaque cover frame before `owner` repaints.
            let _ = unsafe { DwmFlush() };
            self.active = true;
            return true;
        }

        self.finish();
        false
    }

    /// Captures the newly painted target theme behind the opaque overlay and immediately renders
    /// the first blended frame so there is zero dead pause after clicking.
    pub fn commit_transition(&mut self, owner: HWND) -> bool {
        if !self.active || self.hwnd.0.is_null() {
            return false;
        }
        let overlay_hwnd = self.hwnd;
        let Some(st) = self.state_mut() else {
            self.finish();
            return false;
        };
        let (Some(from), Some(to), Some(blend)) =
            (st.from.as_ref(), st.to.as_mut(), st.blend.as_mut())
        else {
            self.finish();
            return false;
        };
        if !to.capture_client(owner) {
            self.finish();
            return false;
        }

        let weight = fade_ease_weight(THEME_FADE_INITIAL_KICK);
        blend_dib_surfaces(from.pixels(), to.pixels(), blend.pixels_mut(), weight);
        Self::present_blend(overlay_hwnd, blend);

        // Offset start slightly back so Frame 0 immediately shows ~15% smooth progress and
        // subsequent timer ticks continue monotonically with zero jump.
        let kick_dur =
            std::time::Duration::from_secs_f32(THEME_FADE_SECS * THEME_FADE_INITIAL_KICK);
        self.start = std::time::Instant::now()
            .checked_sub(kick_dur)
            .unwrap_or_else(std::time::Instant::now);
        true
    }

    /// Advances the quadratic ease-out cross-fade. Returns `false` when finished and hidden.
    pub fn tick(&mut self) -> bool {
        if !self.active || self.hwnd.0.is_null() {
            return false;
        }
        let t = (self.start.elapsed().as_secs_f32() / THEME_FADE_SECS).min(1.0);
        if t >= 1.0 {
            self.finish();
            return false;
        }
        let overlay_hwnd = self.hwnd;
        let Some(st) = self.state_mut() else {
            self.finish();
            return false;
        };
        let (Some(from), Some(to), Some(blend)) =
            (st.from.as_ref(), st.to.as_ref(), st.blend.as_mut())
        else {
            self.finish();
            return false;
        };
        let weight = fade_ease_weight(t);
        blend_dib_surfaces(from.pixels(), to.pixels(), blend.pixels_mut(), weight);
        Self::present_blend(overlay_hwnd, blend);
        true
    }

    /// Hides the reusable overlay immediately and releases temporary DIB buffers (0 idle RAM).
    pub fn finish(&mut self) {
        self.active = false;
        if !self.hwnd.0.is_null() {
            // SAFETY: Hides reusable overlay instantaneously (`DWMWA_TRANSITIONS_FORCEDISABLED` set).
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            if let Some(st) = self.state_mut() {
                st.clear();
            }
        }
    }

    /// Destroys the overlay window permanently during `WM_DESTROY` cleanup.
    pub fn destroy(&mut self) {
        self.active = false;
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys overlay window; `WM_NCDESTROY` frees `FadeOverlayState` + DIBs.
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
        }
    }
}

unsafe extern "system" fn fade_overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Pairs `BeginPaint` with `EndPaint` and blits current blended DIB if active.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const FadeOverlayState;
            if let Some(st) = unsafe { ptr.as_ref() }
                && let Some(blend) = st.blend.as_ref()
            {
                // SAFETY: Blits pre-composited `blend.dc` into paint DC.
                let _ =
                    unsafe { BitBlt(hdc, 0, 0, blend.w, blend.h, Some(blend.dc), 0, 0, SRCCOPY) };
            }
            // SAFETY: Completes paint cycle.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims owned `Box<FadeOverlayState>` (dropping any active `DibSurface`s).
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut FadeOverlayState;
            if !ptr.is_null() {
                // SAFETY: `ptr` came from `Box::into_raw` in `ThemeFadeOverlay::create`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct RunningIndicatorState {
    text: String,
    dot_rgb: u32,
    pal: ThemePalette,
    font: HFONT,
}

/// Click-through, non-activating, always-on-top floating status pill shown in the
/// top-right corner of the primary monitor while automation is `Running` or `Paused`.
/// Zero timers, zero CPU when idle, lazily created and cleanly destroyed on exit.
#[derive(Default)]
pub struct RunningIndicatorOverlay {
    hwnd: HWND,
    visible: bool,
    last_text: String,
    last_dot_rgb: u32,
    last_bg_rgb: u32,
}

impl RunningIndicatorOverlay {
    pub fn show(&mut self, phase: Phase, stop_hotkey: &str, pal: ThemePalette, font: HFONT) {
        let (label, dot_rgb) = match phase {
            Phase::Running => (
                format!("Running \u{00B7} {stop_hotkey} Stop"),
                pal.success_dot_rgb,
            ),
            Phase::Paused => (
                format!("Paused \u{00B7} {stop_hotkey} Stop"),
                pal.accent_rgb,
            ),
            _ => {
                self.hide();
                return;
            }
        };

        let needs_update = !self.visible
            || self.last_text != label
            || self.last_dot_rgb != dot_rgb
            || self.last_bg_rgb != pal.card_bg_rgb;
        if !needs_update && !self.hwnd.0.is_null() {
            return;
        }

        // Measure pill width dynamically for crisp balanced padding.
        let mut text_w = 110i32;
        // SAFETY: Queries screen DC for text measurement and immediately releases it.
        unsafe {
            let hdc = GetDC(None);
            if !hdc.0.is_null() {
                let old_font = SelectObject(hdc, HGDIOBJ(font.0));
                let w = utf16_vec(&label);
                let mut sz = SIZE::default();
                if GetTextExtentPoint32W(hdc, &w, &mut sz).as_bool() {
                    text_w = sz.cx;
                }
                let _ = SelectObject(hdc, old_font);
                let _ = ReleaseDC(None, hdc);
            }
        }
        let pill_w = (text_w + 38).max(144);
        let pill_h = 28i32;

        // Position in top-right corner of the primary monitor work area with 16px margin.
        let mut work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // SAFETY: Queries primary monitor work area via `MonitorFromPoint(0, 0)`.
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                work = mi.rcWork;
            }
        }
        let x = (work.right - pill_w - 16).max(work.left + 8);
        let y = work.top + 16;

        if self.hwnd.0.is_null() && !self.create_window(pal, font) {
            return;
        }

        // SAFETY: Updates heap `RunningIndicatorState` owned by `self.hwnd`.
        let ptr =
            unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) } as *mut RunningIndicatorState;
        if let Some(st) = unsafe { ptr.as_mut() } {
            st.text = label.clone();
            st.dot_rgb = dot_rgb;
            st.pal = pal;
            st.font = font;
        }

        // SAFETY: Repositions topmost click-through pill without activating or stealing focus.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                pill_w,
                pill_h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.visible = true;
        self.last_text = label;
        self.last_dot_rgb = dot_rgb;
        self.last_bg_rgb = pal.card_bg_rgb;
    }

    pub fn hide(&mut self) {
        if self.visible && !self.hwnd.0.is_null() {
            // SAFETY: Hides click-through floating pill cleanly when Idle/Stopping/Faulted.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.visible = false;
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys overlay window; `WM_NCDESTROY` frees `Box<RunningIndicatorState>`.
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
            self.visible = false;
        }
    }

    fn create_window(&mut self, pal: ThemePalette, font: HFONT) -> bool {
        // SAFETY: Queries module instance for overlay class registration.
        let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
            return false;
        };
        let hinstance = HINSTANCE(hmodule.0);
        let class_name: Vec<u16> = "OttoRunningIndicatorOverlay"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(running_indicator_wnd_proc),
            hInstance: hinstance,
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Safe to call repeatedly; returns 0 if already registered.
        let _ = unsafe { RegisterClassExW(&wc) };

        let empty_w: [u16; 1] = [0];
        // SAFETY: Creates click-through, non-activating, topmost layered overlay popup.
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(empty_w.as_ptr()),
                WS_POPUP | WS_DISABLED,
                0,
                0,
                160,
                28,
                None,
                None,
                Some(hinstance),
                None,
            )
        }) else {
            return false;
        };

        let corner = DWMWCP_ROUND;
        let disable_anim: i32 = 1;
        // SAFETY: Configures tasteful translucency (alpha 228), Win11 rounded corners, and no DWM flash.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 228, LWA_ALPHA);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner).cast(),
                std::mem::size_of_val(&corner) as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable_anim).cast(),
                std::mem::size_of_val(&disable_anim) as u32,
            );
        }

        let state = Box::new(RunningIndicatorState {
            text: String::new(),
            dot_rgb: pal.success_dot_rgb,
            pal,
            font,
        });
        // SAFETY: Stores heap state in `GWLP_USERDATA`; freed cleanly in `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize) };
        self.hwnd = hwnd;
        true
    }
}

unsafe extern "system" fn running_indicator_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Pairs `BeginPaint` with `EndPaint`.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rect = RECT::default();
            // SAFETY: Queries overlay client bounds.
            let _ = unsafe { GetClientRect(hwnd, &mut rect) };
            // SAFETY: Reads live `RunningIndicatorState` owned by `hwnd`.
            let ptr =
                unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RunningIndicatorState;
            if let Some(st) = unsafe { ptr.as_ref() } {
                with_double_buffer(hdc, rect, |mem_dc, rc| {
                    fill_solid_rect(mem_dc, rc, st.pal.card_bg_rgb);
                    draw_rounded_box(
                        mem_dc,
                        rc,
                        12.0,
                        st.pal.card_bg_rgb,
                        Some(st.pal.border_rgb),
                    );
                    let cy = (rc.top + rc.bottom) as f32 * 0.5;
                    draw_filled_circle(mem_dc, 14.0, cy, 3.8, st.dot_rgb);

                    let mut text_w = utf16_vec(&st.text);
                    let mut text_rc = RECT {
                        left: 25,
                        top: rc.top,
                        right: rc.right - 10,
                        bottom: rc.bottom,
                    };
                    // SAFETY: Draws status label in selected font and restores previous font.
                    unsafe {
                        let old_font = SelectObject(mem_dc, HGDIOBJ(st.font.0));
                        SetBkMode(mem_dc, TRANSPARENT);
                        SetTextColor(mem_dc, COLORREF(st.pal.fg_rgb));
                        let _ = DrawTextW(
                            mem_dc,
                            &mut text_w,
                            &mut text_rc,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        let _ = SelectObject(mem_dc, old_font);
                    }
                });
            }
            // SAFETY: Completes paint cycle.
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims heap `RunningIndicatorState` and clears `GWLP_USERDATA`.
            let ptr =
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut RunningIndicatorState;
            if !ptr.is_null() {
                // SAFETY: `ptr` came from `Box::into_raw` in `RunningIndicatorOverlay::create_window`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_dib_surfaces_exact_endpoints_midpoint_and_opaque_alpha() {
        let from = [0x0010_2030u32, 0x00FF_FFFF, 0x0000_0000];
        let to = [0x0050_6070u32, 0x00FF_FFFF, 0x00FF_0080];
        let mut out = [0u32; 3];

        blend_dib_surfaces(&from, &to, &mut out, 0);
        assert_eq!(out, [0xFF10_2030, 0xFFFF_FFFF, 0xFF00_0000]);

        blend_dib_surfaces(&from, &to, &mut out, 256);
        assert_eq!(out, [0xFF50_6070, 0xFFFF_FFFF, 0xFFFF_0080]);

        blend_dib_surfaces(&from, &to, &mut out, 128);
        assert_eq!(out, [0xFF30_4050, 0xFFFF_FFFF, 0xFF80_0040]);
    }

    #[test]
    fn fade_ease_weight_is_monotonic_and_bounded() {
        assert_eq!(fade_ease_weight(-0.5), 0);
        assert_eq!(fade_ease_weight(0.0), 0);
        assert_eq!(fade_ease_weight(1.0), 256);
        assert_eq!(fade_ease_weight(1.5), 256);
        let mid = fade_ease_weight(0.5);
        assert_eq!(mid, 192);
        let mut prev = 0;
        for step in 0..=20 {
            let w = fade_ease_weight(step as f32 / 20.0);
            assert!(w >= prev);
            prev = w;
        }
    }
}
