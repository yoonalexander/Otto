//! Native Win32 + GDI+ anti-aliased flat workspace renderer & components.
//!
//! Implements Otto's Antigravity-inspired flat monochromatic chrome: integrated
//! title bar, 1px hairline split panes, neutral buttons, icon tooltips, pill
//! toggle switches, custom dropdown triggers, recessed input wells, and DWM
//! rounded window corners. Every GDI/GDI+ handle is freed before returning.

use windows::Win32::Foundation::{
    COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, EndPaint, FillRect, HBRUSH, HDC, HFONT, HGDIOBJ,
    InvalidateRect, PAINTSTRUCT, ScreenToClient, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::Graphics::GdiPlus::{
    DashCapFlat, FillModeAlternate, GdipAddPathArc, GdipAddPathLine, GdipClosePathFigure,
    GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawEllipse, GdipDrawLine, GdipDrawPath,
    GdipFillEllipse, GdipFillPath, GdipSetPenLineCap197819, GdipSetPenLineJoin,
    GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
    GpGraphics, GpPath, GpPen, GpSolidFill, LineCapRound, LineJoinRound, SmoothingModeAntiAlias,
    Status, UnitPixel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DI_NORMAL,
    DefWindowProcW, DestroyWindow, DrawIconEx, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect,
    GetParent, GetPropW, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HICON, IsWindowVisible,
    PostMessageW, RegisterClassExW, RemovePropW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetPropW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_APP, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW, WNDPROC, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
pub const TOOLBAR_H: i32 = 38;
pub const PANE_HDR_H: i32 = 34;
pub const ACTIVITY_HDR_H: i32 = 30;
pub const STATUSBAR_H: i32 = 26;
pub const CAPTION_BTN_W: i32 = 28;
pub const CAPTION_BTN_H: i32 = 26;
pub const CAPTION_BTN_GAP: i32 = 4;
/// Total right-side title-bar cluster width (Theme + Min + Max + Close + right margin).
pub const TITLEBAR_RIGHT_CLUSTER_W: i32 = CAPTION_BTN_W * 4 + CAPTION_BTN_GAP * 3 + 12;

/// Computed dynamic flat-workspace coordinates derived from current client size
/// and animated sidebar width (`0..=SIDEBAR_W`).
#[derive(Debug, Clone, Copy)]
pub struct WorkspaceMetrics {
    pub client_w: i32,
    pub client_h: i32,
    pub sidebar_w: i32,
    pub ws_x: i32,
    pub ws_w: i32,
    pub toolbar_y: i32,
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
        let ws_x = sidebar_w;
        let ws_w = (client_w - ws_x).max(400);
        let toolbar_y = TITLEBAR_H;
        let panes_top = toolbar_y + TOOLBAR_H;
        let statusbar_y = (client_h - STATUSBAR_H).max(panes_top + 120);
        let activity_h = if log_visible { 146 } else { ACTIVITY_HDR_H };
        let activity_top = (statusbar_y - activity_h).max(panes_top + 180);
        let panes_bottom = activity_top;
        // Inspector gets ~48% of workspace width (min 370px, max 450px).
        let inspector_w = ((ws_w * 48) / 100).clamp(370, 450);
        let split_x = (client_w - inspector_w).max(ws_x + 220);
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
            ws_w,
            toolbar_y,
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

/// Enables dark/light DWM attributes AND Win11 rounded window corners.
pub fn apply_dwm_dark_mode(hwnd: HWND, dark: bool) {
    let val: i32 = i32::from(dark);
    let ptr = (&raw const val).cast();
    let size = std::mem::size_of::<i32>() as u32;
    // SAFETY: `hwnd` is a valid top-level window and `val` is a stack `BOOL`/`i32`.
    let res = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) };
    if res.is_err() {
        // SAFETY: Legacy Win10 attribute ID 19 with identical `i32` payload.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(19), ptr, size) };
    }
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

/// Draws a silky anti-aliased rounded rectangle using GDI+ `SmoothingModeAntiAlias`.
pub fn draw_rounded_box(hdc: HDC, rect: RECT, radius: f32, fill_rgb: u32, border_rgb: Option<u32>) {
    let w = (rect.right - rect.left) as f32;
    let h = (rect.bottom - rect.top) as f32;
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let inset = if border_rgb.is_some() { 0.5 } else { 0.0 };
    let x = rect.left as f32 + inset;
    let y = rect.top as f32 + inset;
    let rw = (w - inset * 2.0 - 0.5).max(1.0);
    let rh = (h - inset * 2.0 - 0.5).max(1.0);

    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics over valid `hdc`, draws path, deletes all handles.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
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

/// Paints the flat Antigravity-inspired split-pane workspace:
/// - Seamless L-shaped `#131313` chrome (title bar + collapsible sidebar, no divider between them)
/// - Smooth 10px anti-aliased rounded top-left inner workspace corner + 1px hairline border
/// - Real embedded Otto app icon in top-left
/// - Flat 1px `#242424` split dividers, recessed input wells, and compact RGB swatch.
#[allow(clippy::too_many_arguments)]
pub fn paint_workspace_chrome(
    main_hwnd: HWND,
    hdc: HDC,
    m: WorkspaceMetrics,
    pal: &ThemePalette,
    app_icon: HICON,
    pixel_color: Option<RgbColor>,
    log_visible: bool,
    edit_hwnds: &[HWND],
    focused_edit: Option<HWND>,
) {
    // 1. Seamless L-shaped chrome background (`#131313` dark / `#F2F2F2` light)
    fill_solid_rect(
        hdc,
        RECT {
            left: 0,
            top: 0,
            right: m.client_w,
            bottom: TITLEBAR_H,
        },
        pal.sidebar_bg_rgb,
    );
    if m.sidebar_w > 0 {
        fill_solid_rect(
            hdc,
            RECT {
                left: 0,
                top: TITLEBAR_H,
                right: m.sidebar_w,
                bottom: m.client_h,
            },
            pal.sidebar_bg_rgb,
        );
    }

    // Real embedded Otto app icon in top-left of title bar (18x18 crisp).
    if !app_icon.0.is_null() {
        // SAFETY: Draws valid `HICON` onto `hdc` at `(12, 9)` sized `18x18`.
        let _ = unsafe { DrawIconEx(hdc, 12, 9, app_icon, 18, 18, 0, None, DI_NORMAL) };
    } else {
        let mark_rect = RECT {
            left: 12,
            top: 10,
            right: 28,
            bottom: 26,
        };
        draw_rounded_box(hdc, mark_rect, 5.0, pal.accent_rgb, None);
        draw_filled_circle(hdc, 20.0, 18.0, 2.8, pal.accent_fg_rgb);
    }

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

    // 2. Main Workspace Canvas (`ws_x..client_w`, `TITLEBAR_H..activity_top`)
    fill_solid_rect(
        hdc,
        RECT {
            left: m.ws_x,
            top: TITLEBAR_H,
            right: m.client_w,
            bottom: m.activity_top,
        },
        pal.bg_rgb,
    );

    if m.sidebar_w > 0 {
        let r = 10.0f32;
        let x0 = m.ws_x as f32 + 0.5;
        let y0 = TITLEBAR_H as f32 + 0.5;
        let x1 = m.client_w as f32;
        let y1 = m.client_h as f32;

        fill_solid_rect(
            hdc,
            RECT {
                left: m.ws_x,
                top: TITLEBAR_H,
                right: m.ws_x + 12,
                bottom: TITLEBAR_H + 12,
            },
            pal.sidebar_bg_rgb,
        );

        let mut g: *mut GpGraphics = std::ptr::null_mut();
        // SAFETY: Creates GDI+ graphics + path over valid `hdc`, draws smooth 10px rounded
        // top-left workspace corner & 1px hairline border, deletes all GDI+ handles.
        unsafe {
            if GdipCreateFromHDC(hdc, &mut g) == Status(0) && !g.is_null() {
                let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);

                let mut fill_path: *mut GpPath = std::ptr::null_mut();
                if GdipCreatePath(FillModeAlternate, &mut fill_path) == Status(0)
                    && !fill_path.is_null()
                {
                    let _ = GdipAddPathArc(fill_path, x0, y0, r * 2.0, r * 2.0, 180.0, 90.0);
                    let _ = GdipAddPathLine(fill_path, x0 + r, y0, x0 + r + 4.0, y0);
                    let _ =
                        GdipAddPathLine(fill_path, x0 + r + 4.0, y0, x0 + r + 4.0, y0 + r + 4.0);
                    let _ =
                        GdipAddPathLine(fill_path, x0 + r + 4.0, y0 + r + 4.0, x0, y0 + r + 4.0);
                    let _ = GdipClosePathFigure(fill_path);
                    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
                    if GdipCreateSolidFill(colorref_to_argb(pal.bg_rgb, 0xFF), &mut brush)
                        == Status(0)
                        && !brush.is_null()
                    {
                        let _ = GdipFillPath(g, brush.cast::<GpBrush>(), fill_path);
                        let _ = GdipDeleteBrush(brush.cast::<GpBrush>());
                    }
                    let _ = GdipDeletePath(fill_path);
                }

                let mut stroke_path: *mut GpPath = std::ptr::null_mut();
                if GdipCreatePath(FillModeAlternate, &mut stroke_path) == Status(0)
                    && !stroke_path.is_null()
                {
                    let _ = GdipAddPathLine(stroke_path, x0, y1, x0, y0 + r);
                    let _ = GdipAddPathArc(stroke_path, x0, y0, r * 2.0, r * 2.0, 180.0, 90.0);
                    let _ = GdipAddPathLine(stroke_path, x0 + r, y0, x1, y0);
                    let mut pen: *mut GpPen = std::ptr::null_mut();
                    if GdipCreatePen1(
                        colorref_to_argb(pal.border_rgb, 0xFF),
                        1.0,
                        UnitPixel,
                        &mut pen,
                    ) == Status(0)
                        && !pen.is_null()
                    {
                        let _ = GdipDrawPath(g, pen, stroke_path);
                        let _ = GdipDeletePen(pen);
                    }
                    let _ = GdipDeletePath(stroke_path);
                }
                let _ = GdipDeleteGraphics(g);
            }
        }
    } else {
        fill_solid_rect(
            hdc,
            RECT {
                left: 0,
                top: TITLEBAR_H,
                right: m.client_w,
                bottom: TITLEBAR_H + 1,
            },
            pal.border_rgb,
        );
    }

    let inner_x = if m.sidebar_w > 0 { m.ws_x + 1 } else { 0 };

    // 1px hairline under Workspace Toolbar
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_x,
            top: m.panes_top - 1,
            right: m.client_w,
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

    // 3. Docked Bottom Activity Panel (`activity_top..statusbar_y`)
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_x,
            top: m.activity_top,
            right: m.client_w,
            bottom: m.statusbar_y,
        },
        pal.card_bg_rgb,
    );
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_x,
            top: m.activity_top,
            right: m.client_w,
            bottom: m.activity_top + 1,
        },
        pal.border_rgb,
    );
    if log_visible {
        fill_solid_rect(
            hdc,
            RECT {
                left: inner_x,
                top: m.activity_top + ACTIVITY_HDR_H,
                right: m.client_w,
                bottom: m.activity_top + ACTIVITY_HDR_H + 1,
            },
            pal.border_rgb,
        );
    }

    // 4. Compact Bottom Status Bar (`statusbar_y..client_h`)
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_x,
            top: m.statusbar_y,
            right: m.client_w,
            bottom: m.client_h,
        },
        pal.sidebar_bg_rgb,
    );
    fill_solid_rect(
        hdc,
        RECT {
            left: inner_x,
            top: m.statusbar_y,
            right: m.client_w,
            bottom: m.statusbar_y + 1,
        },
        pal.border_rgb,
    );

    // 5. Flat 5px-radius recessed input wells around all visible EDIT controls
    for &edit in edit_hwnds {
        // SAFETY: Queries visibility and bounds of a valid child EDIT HWND.
        if !unsafe { IsWindowVisible(edit) }.as_bool() {
            continue;
        }
        let mut wr = RECT::default();
        // SAFETY: Reads screen rect of valid child EDIT and converts to main client coords.
        if unsafe { GetWindowRect(edit, &mut wr) }.is_ok() {
            let mut tl = POINT {
                x: wr.left,
                y: wr.top,
            };
            let mut br = POINT {
                x: wr.right,
                y: wr.bottom,
            };
            // SAFETY: Converts screen points to `main_hwnd` client coordinates.
            unsafe {
                let _ = ScreenToClient(main_hwnd, &mut tl);
                let _ = ScreenToClient(main_hwnd, &mut br);
            }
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

/// Draws a crisp anti-aliased Sun (when in Dark mode) or Moon (when in Light mode)
/// theme toggle icon button matching the title-bar icon style.
pub fn draw_theme_icon_button(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    is_dark: bool,
    hovered: bool,
) {
    let pressed = (dis.item_state & ODS_SELECTED) != 0;
    fill_solid_rect(dis.hdc, dis.rc_item, pal.sidebar_bg_rgb);
    if pressed {
        draw_rounded_box(dis.hdc, dis.rc_item, 6.0, pal.control_pressed_rgb, None);
    } else if hovered {
        draw_rounded_box(dis.hdc, dis.rc_item, 6.0, pal.control_hover_rgb, None);
    }
    let color = if hovered || pressed {
        pal.fg_rgb
    } else {
        pal.muted_fg_rgb
    };
    let cx = (dis.rc_item.left + dis.rc_item.right) as f32 * 0.5;
    let cy = (dis.rc_item.top + dis.rc_item.bottom) as f32 * 0.5;

    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Draws anti-aliased Sun or Moon icon via GDI+ and deletes all handles.
    unsafe {
        if GdipCreateFromHDC(dis.hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(colorref_to_argb(color, 0xFF), 1.4, UnitPixel, &mut pen) == Status(0)
            && !pen.is_null()
        {
            let _ = GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            if is_dark {
                // Sun icon (click to switch to Light mode)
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
                // Crescent Moon icon (click to switch to Dark mode)
                let mut brush: *mut GpSolidFill = std::ptr::null_mut();
                if GdipCreateSolidFill(colorref_to_argb(color, 0xFF), &mut brush) == Status(0)
                    && !brush.is_null()
                {
                    let _ =
                        GdipFillEllipse(g, brush.cast::<GpBrush>(), cx - 5.5, cy - 5.5, 11.0, 11.0);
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
                if GdipCreateSolidFill(colorref_to_argb(cut_bg, 0xFF), &mut cut_brush) == Status(0)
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

    fill_solid_rect(dis.hdc, dis.rc_item, parent_bg_rgb);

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
            draw_rounded_box(dis.hdc, dis.rc_item, 6.0, fill, None);
        }
        let mut buf = [0u16; 16];
        // SAFETY: Reads caption glyph into a stack buffer.
        let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
        let clamped = len.min(buf.len());
        let mut tr = dis.rc_item;
        // SAFETY: Draws centered caption glyph and restores font.
        unsafe {
            let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
            SetBkMode(dis.hdc, TRANSPARENT);
            SetTextColor(dis.hdc, COLORREF(fg));
            let _ = DrawTextW(
                dis.hdc,
                &mut buf[..clamped],
                &mut tr,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(dis.hdc, old_font);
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
                let border = if focused { Some(pal.accent_rgb) } else { None };
                let fg = if hovered || pressed {
                    pal.fg_rgb
                } else {
                    pal.muted_fg_rgb
                };
                (fill, border, fg)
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
        draw_rounded_box(dis.hdc, dis.rc_item, 5.0, fill_rgb, border_rgb);
    }

    let mut buf = [0u16; 128];
    // SAFETY: Reads button caption into a stack UTF-16 buffer.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
    let clamped = len.min(buf.len());
    let (align, mut text_rect) = if matches!(variant, ButtonVariant::GhostLeft) {
        (
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            RECT {
                left: dis.rc_item.left + 10,
                top: dis.rc_item.top,
                right: dis.rc_item.right - 8,
                bottom: dis.rc_item.bottom,
            },
        )
    } else {
        (
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            dis.rc_item,
        )
    };

    // SAFETY: Selects font, sets transparent text mode, draws caption, restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(text_rgb));
        let _ = DrawTextW(dis.hdc, &mut buf[..clamped], &mut text_rect, align);
        let _ = SelectObject(dis.hdc, old_font);
    }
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
    fill_solid_rect(dis.hdc, dis.rc_item, parent_bg_rgb);

    let cy = (dis.rc_item.top + dis.rc_item.bottom) / 2;
    let track = RECT {
        left: dis.rc_item.left + 1,
        top: cy - 9,
        right: dis.rc_item.left + 33,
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
    draw_rounded_box(dis.hdc, track, 9.0, track_fill, track_border);

    let left_cx = track.left as f32 + 9.0;
    let right_cx = track.right as f32 - 9.0;
    let knob_cx = left_cx + (right_cx - left_cx) * t;
    let knob_rgb = if checked {
        pal.accent_fg_rgb
    } else {
        pal.fg_rgb
    };
    draw_filled_circle(dis.hdc, knob_cx, cy as f32, 6.0, knob_rgb);

    let mut buf = [0u16; 96];
    // SAFETY: Reads toggle label text into a stack UTF-16 buffer.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
    let clamped = len.min(buf.len());
    let mut text_rect = RECT {
        left: track.right + 8,
        top: dis.rc_item.top,
        right: dis.rc_item.right,
        bottom: dis.rc_item.bottom,
    };

    // SAFETY: Draws toggle label beside the pill track and restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(pal.fg_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut buf[..clamped],
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(dis.hdc, old_font);
    }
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

    fill_solid_rect(dis.hdc, dis.rc_item, parent_bg_rgb);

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
    draw_rounded_box(dis.hdc, dis.rc_item, 5.0, fill_rgb, border_rgb);

    let mut text_w = utf16_vec(selected_text);
    let mut text_rect = RECT {
        left: dis.rc_item.left + 9,
        top: dis.rc_item.top,
        right: dis.rc_item.right - 22,
        bottom: dis.rc_item.bottom,
    };

    // SAFETY: Draws selected dropdown label with transparent background and restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(pal.fg_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut text_w,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = SelectObject(dis.hdc, old_font);
    }

    let chev_cx = dis.rc_item.right as f32 - 12.0;
    let chev_cy = (dis.rc_item.top + dis.rc_item.bottom) as f32 * 0.5;
    let chev_rgb = if open {
        pal.accent_rgb
    } else {
        pal.muted_fg_rgb
    };
    draw_chevron_down(dis.hdc, chev_cx, chev_cy, 3.4, chev_rgb);
}

/// Renders the flat workspace toolbar status indicator (`● Idle`, `● Running`, `● Paused`, `● Fault`)
/// without any enclosing pill box.
pub fn draw_status_indicator(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    phase: Option<Phase>,
    font: HFONT,
) {
    fill_solid_rect(dis.hdc, dis.rc_item, pal.bg_rgb);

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

    let cy = (dis.rc_item.top + dis.rc_item.bottom) as f32 * 0.5;
    draw_filled_circle(dis.hdc, dis.rc_item.left as f32 + 5.0, cy, 3.5, dot_rgb);

    let mut display_w = utf16_vec(&clean_label);
    let mut text_rect = RECT {
        left: dis.rc_item.left + 15,
        top: dis.rc_item.top,
        right: dis.rc_item.right,
        bottom: dis.rc_item.bottom,
    };

    // SAFETY: Draws flat status text beside the dot and restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(text_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut display_w,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = SelectObject(dis.hdc, old_font);
    }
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
