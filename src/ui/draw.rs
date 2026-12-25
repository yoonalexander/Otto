//! Native Win32 + GDI+ anti-aliased custom-painting component library.
//!
//! Renders Otto's smooth rounded cards, pill/flat buttons, custom dropdown fields,
//! pill toggle switches, recessed input wells, status pill badge, profile pills,
//! structured action rows, live RGB color swatch, and Win10/11 DWM chrome.
//! Every GDI+ and GDI handle created here is strictly freed before returning
//! (zero leaks). Hover tracking uses `WM_MOUSEMOVE` + `TrackMouseEvent(TME_LEAVE)`
//! (zero timers).

use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, FillRect, HDC, HFONT, HGDIOBJ, InvalidateRect,
    ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::Graphics::GdiPlus::{
    DashCapFlat, FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC,
    GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics,
    GdipDeletePath, GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillEllipse, GdipFillPath,
    GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetSmoothingMode, GdiplusShutdown,
    GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill,
    LineCapRound, LineJoinRound, SmoothingModeAntiAlias, Status, UnitPixel,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWLP_WNDPROC, GetPropW, GetWindowRect, GetWindowTextW, IsWindowVisible,
    RemovePropW, SendMessageW, SetPropW, SetWindowLongPtrW, WM_MOUSEMOVE, WM_NCDESTROY, WNDPROC,
};
use windows::core::{BOOL, PCWSTR};

use crate::automation::control::Phase;
use crate::display::RgbColor;

use super::model::{ThemePalette, parse_action_row, rgb};

pub const ODT_LISTBOX: u32 = 2;
pub const ODT_BUTTON: u32 = 4;
pub const ODT_STATIC: u32 = 5;

pub const ODS_SELECTED: u32 = 0x0001;
pub const ODS_DISABLED: u32 = 0x0004;
pub const ODS_FOCUS: u32 = 0x0010;

pub const SS_OWNERDRAW: u32 = 0x0000_000D;
pub const LBS_HASSTRINGS: u32 = 0x0040;
pub const LBS_NOINTEGRALHEIGHT: u32 = 0x0100;
pub const LB_GETTEXT: u32 = 0x0189;
pub const LB_GETTEXTLEN: u32 = 0x018A;
pub const LB_SETITEMHEIGHT: u32 = 0x01A0;
pub const WM_MOUSELEAVE: u32 = 0x02A3;

pub const PROFILE_ROW_HEIGHT: i32 = 30;
pub const ACTION_ROW_HEIGHT: i32 = 36;

/// Layout constants shared between `win.rs` and `draw.rs` so painted cards and
/// child controls align pixel-for-pixel.
pub const SIDEBAR_WIDTH: i32 = 236;
pub const CANVAS_LEFT: i32 = 256;
pub const CANVAS_WIDTH: i32 = 710;

pub const GUARDS_CARD_RECT: RECT = RECT {
    left: 14,
    top: 274,
    right: 222,
    bottom: 576,
};

pub const PIXEL_SWATCH_RECT: RECT = RECT {
    left: 26,
    top: 398,
    right: 46,
    bottom: 418,
};

pub const ACTIONS_CARD_RECT: RECT = RECT {
    left: CANVAS_LEFT,
    top: 78,
    right: CANVAS_LEFT + CANVAS_WIDTH,
    bottom: 292,
};

pub const EDITOR_CARD_RECT: RECT = RECT {
    left: CANVAS_LEFT,
    top: 304,
    right: CANVAS_LEFT + CANVAS_WIDTH,
    bottom: 518,
};

pub const LOG_CARD_RECT: RECT = RECT {
    left: CANVAS_LEFT,
    top: 530,
    right: CANVAS_LEFT + CANVAS_WIDTH,
    bottom: 690,
};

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

/// Win32 ABI-compatible `MEASUREITEMSTRUCT` (`winuser.h`).
#[repr(C)]
pub struct MeasureItemStruct {
    pub ctl_type: u32,
    pub ctl_id: u32,
    pub item_id: u32,
    pub item_width: u32,
    pub item_height: u32,
    pub item_data: usize,
}

/// Visual hierarchy variant for owner-drawn buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
    Subtle,
}

pub fn utf16_vec(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Enables dark/light title bar AND Win11 rounded window corners via DWM.
pub fn apply_dwm_dark_mode(hwnd: HWND, dark: bool) {
    let val: i32 = i32::from(dark);
    let ptr = (&raw const val).cast();
    let size = std::mem::size_of::<i32>() as u32;
    // SAFETY: `hwnd` is a valid top-level window and `val` is a stack `BOOL`/`i32`
    // matching `DWMWA_USE_IMMERSIVE_DARK_MODE` (attribute 20, fallback 19 on Win10 1903/1909).
    let res = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) };
    if res.is_err() {
        // SAFETY: Legacy Win10 attribute ID 19 with identical `i32` payload.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(19), ptr, size) };
    }
    let corner = DWMWCP_ROUND;
    // SAFETY: Requests Win11 rounded outer corners (gracefully ignored on Win10).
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
                // SAFETY: Marks hovered and registers one-shot `TME_LEAVE` notification.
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
                }
            }
        }
        WM_MOUSELEAVE => {
            // SAFETY: Clears hover flag and repaints control cleanly.
            unsafe {
                let _ = RemovePropW(hwnd, PCWSTR(PROP_HOVER.as_ptr()));
                let _ = InvalidateRect(Some(hwnd), None, false);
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
/// Strictly deletes all created GDI+ handles before returning (zero leaks).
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
    // SAFETY: Creates GDI+ graphics context over valid `hdc`, sets anti-aliasing, draws path,
    // and deletes every allocated GDI+ brush/pen/path/graphics before returning.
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
        if GdipCreatePen1(colorref_to_argb(color_rgb, 0xFF), 1.5, UnitPixel, &mut pen) == Status(0)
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

/// Draws a crisp anti-aliased checkmark for the active item inside custom dropdown popups.
pub fn draw_checkmark(hdc: HDC, cx: f32, cy: f32, color_rgb: u32) {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    // SAFETY: Creates GDI+ graphics + rounded pen over valid `hdc`, draws checkmark, deletes both.
    unsafe {
        if GdipCreateFromHDC(hdc, &mut g) != Status(0) || g.is_null() {
            return;
        }
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(colorref_to_argb(color_rgb, 0xFF), 1.6, UnitPixel, &mut pen) == Status(0)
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

/// Paints a smooth GDI+ recessed rounded input well around a borderless `EDIT` control.
pub fn paint_edit_well(hdc: HDC, edit_rect: RECT, pal: &ThemePalette, focused: bool) {
    let well = RECT {
        left: edit_rect.left - 6,
        top: edit_rect.top - 4,
        right: edit_rect.right + 6,
        bottom: edit_rect.bottom + 4,
    };
    let border = if focused {
        pal.accent_rgb
    } else {
        pal.control_border_rgb
    };
    draw_rounded_box(hdc, well, 7.0, pal.control_bg_rgb, Some(border));
}

/// Paints the entire Antigravity-style 2-column workspace chrome: matte obsidian sidebar,
/// 1px divider, canvas, brand mark, smooth 12px-radius cards, recessed input wells,
/// and the live Pixel Color RGB swatch.
#[allow(clippy::too_many_arguments)]
pub fn paint_workspace_chrome(
    main_hwnd: HWND,
    hdc: HDC,
    client: RECT,
    pal: &ThemePalette,
    pixel_color: Option<RgbColor>,
    log_visible: bool,
    edit_hwnds: &[HWND],
    focused_edit: Option<HWND>,
) {
    let sidebar_rect = RECT {
        left: 0,
        top: 0,
        right: SIDEBAR_WIDTH,
        bottom: client.bottom,
    };
    let divider_rect = RECT {
        left: SIDEBAR_WIDTH,
        top: 0,
        right: SIDEBAR_WIDTH + 1,
        bottom: client.bottom,
    };
    let main_rect = RECT {
        left: SIDEBAR_WIDTH + 1,
        top: 0,
        right: client.right,
        bottom: client.bottom,
    };

    fill_solid_rect(hdc, sidebar_rect, pal.sidebar_bg_rgb);
    fill_solid_rect(hdc, divider_rect, pal.border_subtle_rgb);
    fill_solid_rect(hdc, main_rect, pal.bg_rgb);

    // Brand mark: smooth warm-amber rounded square with crisp dark inner core.
    let mark_rect = RECT {
        left: 16,
        top: 19,
        right: 36,
        bottom: 39,
    };
    draw_rounded_box(hdc, mark_rect, 6.0, pal.accent_rgb, None);
    draw_filled_circle(hdc, 26.0, 29.0, 3.0, pal.accent_fg_rgb);

    // Sidebar Active Guards card + subtle internal dividers.
    draw_rounded_box(
        hdc,
        GUARDS_CARD_RECT,
        12.0,
        pal.card_bg_rgb,
        Some(pal.border_rgb),
    );
    fill_solid_rect(
        hdc,
        RECT {
            left: GUARDS_CARD_RECT.left + 12,
            top: 382,
            right: GUARDS_CARD_RECT.right - 12,
            bottom: 383,
        },
        pal.border_subtle_rgb,
    );
    fill_solid_rect(
        hdc,
        RECT {
            left: GUARDS_CARD_RECT.left + 12,
            top: 478,
            right: GUARDS_CARD_RECT.right - 12,
            bottom: 479,
        },
        pal.border_subtle_rgb,
    );

    // Live Pixel Color RGB Swatch inside Active Guards card.
    match pixel_color {
        Some(c) => {
            draw_rounded_box(
                hdc,
                PIXEL_SWATCH_RECT,
                6.0,
                rgb(c.r, c.g, c.b),
                Some(pal.fg_rgb),
            );
        }
        None => {
            draw_rounded_box(
                hdc,
                PIXEL_SWATCH_RECT,
                6.0,
                pal.control_bg_rgb,
                Some(pal.control_border_rgb),
            );
        }
    }

    // Main canvas smooth 12px-radius cards.
    draw_rounded_box(
        hdc,
        ACTIONS_CARD_RECT,
        12.0,
        pal.card_bg_rgb,
        Some(pal.border_rgb),
    );
    draw_rounded_box(
        hdc,
        EDITOR_CARD_RECT,
        12.0,
        pal.card_bg_rgb,
        Some(pal.border_rgb),
    );
    // Subtle internal divider separating Action Editor from Run Options strip.
    fill_solid_rect(
        hdc,
        RECT {
            left: EDITOR_CARD_RECT.left + 14,
            top: 463,
            right: EDITOR_CARD_RECT.right - 14,
            bottom: 464,
        },
        pal.border_subtle_rgb,
    );

    // Paint smooth recessed rounded input wells around all currently visible EDIT controls.
    for &edit in edit_hwnds {
        // SAFETY: Queries visibility and screen bounds of a valid child EDIT HWND.
        let visible = unsafe { IsWindowVisible(edit) }.as_bool();
        if !visible {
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
            let r = RECT {
                left: tl.x,
                top: tl.y,
                right: br.x,
                bottom: br.y,
            };
            paint_edit_well(hdc, r, pal, focused_edit == Some(edit));
        }
    }

    let log_card = if log_visible {
        LOG_CARD_RECT
    } else {
        RECT {
            bottom: LOG_CARD_RECT.top + 38,
            ..LOG_CARD_RECT
        }
    };
    draw_rounded_box(hdc, log_card, 12.0, pal.card_bg_rgb, Some(pal.border_rgb));
}

/// Renders an owner-drawn anti-aliased rounded button (`BS_OWNERDRAW`) with clear hierarchy
/// and full hover, pressed, focus, and disabled states.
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

    let (fill_rgb, border_rgb, text_rgb) = if disabled {
        (
            pal.control_bg_rgb,
            Some(pal.border_subtle_rgb),
            pal.disabled_fg_rgb,
        )
    } else {
        match variant {
            ButtonVariant::Primary => {
                let fill = if pressed {
                    pal.accent_pressed_rgb
                } else if hovered {
                    pal.accent_hover_rgb
                } else {
                    pal.accent_rgb
                };
                let border = if focused { Some(pal.fg_rgb) } else { None };
                (fill, border, pal.accent_fg_rgb)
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
            ButtonVariant::Subtle => {
                let fill = if pressed {
                    pal.control_pressed_rgb
                } else if hovered {
                    pal.control_hover_rgb
                } else {
                    parent_bg_rgb
                };
                let border = if focused {
                    Some(pal.accent_rgb)
                } else if hovered || pressed {
                    Some(pal.control_border_rgb)
                } else {
                    Some(pal.border_rgb)
                };
                (fill, border, pal.fg_rgb)
            }
        }
    };

    let h = (dis.rc_item.bottom - dis.rc_item.top) as f32;
    let radius = match variant {
        ButtonVariant::Primary => h * 0.5,
        _ if h <= 24.0 => 7.0,
        _ => 8.0,
    };
    draw_rounded_box(dis.hdc, dis.rc_item, radius, fill_rgb, border_rgb);

    let mut buf = [0u16; 128];
    // SAFETY: Reads button caption into a stack UTF-16 buffer.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
    let clamped = len.min(buf.len());
    let mut text_rect = dis.rc_item;

    // SAFETY: Selects font, sets transparent text mode, draws centered caption, restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(text_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut buf[..clamped],
            &mut text_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(dis.hdc, old_font);
    }
}

/// Renders a sleek anti-aliased pill toggle switch (`34x18` track + smooth circular knob + label).
pub fn draw_toggle_switch(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    parent_bg_rgb: u32,
    checked: bool,
    hovered: bool,
    font: HFONT,
) {
    let focused = (dis.item_state & ODS_FOCUS) != 0;
    fill_solid_rect(dis.hdc, dis.rc_item, parent_bg_rgb);

    let cy = (dis.rc_item.top + dis.rc_item.bottom) / 2;
    let track = RECT {
        left: dis.rc_item.left + 1,
        top: cy - 9,
        right: dis.rc_item.left + 35,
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

    let knob_cx = if checked {
        track.right as f32 - 9.0
    } else {
        track.left as f32 + 9.0
    };
    let knob_rgb = if checked {
        pal.accent_fg_rgb
    } else {
        pal.fg_rgb
    };
    draw_filled_circle(dis.hdc, knob_cx, cy as f32, 6.2, knob_rgb);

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

/// Renders a custom flat rounded dropdown trigger field with smooth anti-aliased chevron.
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
        pal.accent_rgb
    } else {
        pal.control_border_rgb
    };
    draw_rounded_box(dis.hdc, dis.rc_item, 8.0, fill_rgb, Some(border_rgb));

    let mut text_w = utf16_vec(selected_text);
    let mut text_rect = RECT {
        left: dis.rc_item.left + 10,
        top: dis.rc_item.top,
        right: dis.rc_item.right - 24,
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

    let chev_cx = dis.rc_item.right as f32 - 13.0;
    let chev_cy = (dis.rc_item.top + dis.rc_item.bottom) as f32 * 0.5;
    let chev_rgb = if open {
        pal.accent_rgb
    } else {
        pal.muted_fg_rgb
    };
    draw_chevron_down(dis.hdc, chev_cx, chev_cy, 3.6, chev_rgb);
}

/// Renders the top-header Status Pill Badge (`SS_OWNERDRAW`) with an accessible
/// color dot + text label (`[IDLE]`, `[RUNNING]`, `[PAUSED]`, `[FAULT]`, `[ERROR]`).
pub fn draw_status_pill(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    phase: Option<Phase>,
    font_bold: HFONT,
) {
    fill_solid_rect(dis.hdc, dis.rc_item, pal.bg_rgb);

    let mut buf = [0u16; 160];
    // SAFETY: Reads status label text from the static control into a stack buffer.
    let len = unsafe { GetWindowTextW(dis.hwnd_item, &mut buf) } as usize;
    let text = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let is_error = text.contains("[ERROR]") || text.contains("[FAULT]");

    let (dot_rgb, border_rgb, text_rgb) = if is_error || phase == Some(Phase::Faulted) {
        (pal.error_dot_rgb, pal.danger_border_rgb, pal.danger_fg_rgb)
    } else {
        match phase {
            Some(Phase::Running) => (pal.success_dot_rgb, pal.border_rgb, pal.fg_rgb),
            Some(Phase::Paused) => (pal.warn_dot_rgb, pal.border_rgb, pal.fg_rgb),
            Some(Phase::Stopping) => (pal.warn_dot_rgb, pal.border_rgb, pal.muted_fg_rgb),
            _ => (pal.idle_dot_rgb, pal.border_rgb, pal.muted_fg_rgb),
        }
    };

    let pill_rect = dis.rc_item;
    let radius = (pill_rect.bottom - pill_rect.top) as f32 * 0.5;
    draw_rounded_box(
        dis.hdc,
        pill_rect,
        radius,
        pal.card_bg_rgb,
        Some(border_rgb),
    );

    let cy = (pill_rect.top + pill_rect.bottom) as f32 * 0.5;
    draw_filled_circle(dis.hdc, pill_rect.left as f32 + 12.0, cy, 3.8, dot_rgb);

    let display = text.strip_prefix("Status: ").unwrap_or(&text);
    let mut display_w = utf16_vec(display);
    let mut text_rect = RECT {
        left: pill_rect.left + 22,
        top: pill_rect.top,
        right: pill_rect.right - 10,
        bottom: pill_rect.bottom,
    };

    // SAFETY: Draws status text inside the pill with transparent background and restores font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font_bold.0));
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

fn read_listbox_item_text(listbox: HWND, item_id: u32) -> Option<String> {
    if item_id == u32::MAX {
        return None;
    }
    // SAFETY: Queries UTF-16 length of the listbox item string.
    let len = unsafe {
        SendMessageW(
            listbox,
            LB_GETTEXTLEN,
            Some(WPARAM(item_id as usize)),
            Some(LPARAM(0)),
        )
    }
    .0;
    if len <= 0 || len > 512 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    // SAFETY: `buf` has space for `len + 1` UTF-16 code units including NUL terminator.
    let copied = unsafe {
        SendMessageW(
            listbox,
            LB_GETTEXT,
            Some(WPARAM(item_id as usize)),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        )
    }
    .0;
    if copied < 0 {
        return None;
    }
    Some(String::from_utf16_lossy(
        &buf[..(copied as usize).min(buf.len())],
    ))
}

/// Renders an owner-drawn sidebar Profile List row with a smooth rounded pill active highlight.
pub fn draw_profile_row(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    font_regular: HFONT,
    font_bold: HFONT,
) {
    fill_solid_rect(dis.hdc, dis.rc_item, pal.sidebar_bg_rgb);
    let Some(name) = read_listbox_item_text(dis.hwnd_item, dis.item_id) else {
        return;
    };
    let selected = (dis.item_state & ODS_SELECTED) != 0;

    let pill = RECT {
        left: dis.rc_item.left + 2,
        top: dis.rc_item.top + 2,
        right: dis.rc_item.right - 2,
        bottom: dis.rc_item.bottom - 2,
    };

    if selected {
        draw_rounded_box(
            dis.hdc,
            pill,
            8.0,
            pal.accent_subtle_rgb,
            Some(pal.accent_rgb),
        );
        let cy = (pill.top + pill.bottom) as f32 * 0.5;
        draw_filled_circle(dis.hdc, pill.left as f32 + 11.0, cy, 3.0, pal.accent_rgb);
    }

    let mut name_w = utf16_vec(&name);
    let mut text_rect = RECT {
        left: pill.left + if selected { 22 } else { 12 },
        top: pill.top,
        right: pill.right - 8,
        bottom: pill.bottom,
    };
    let font = if selected { font_bold } else { font_regular };
    let text_rgb = if selected {
        pal.fg_rgb
    } else {
        pal.muted_fg_rgb
    };

    // SAFETY: Draws profile row label and restores previous GDI font.
    unsafe {
        let old_font = SelectObject(dis.hdc, HGDIOBJ(font.0));
        SetBkMode(dis.hdc, TRANSPARENT);
        SetTextColor(dis.hdc, COLORREF(text_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut name_w,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        let _ = SelectObject(dis.hdc, old_font);
    }
}

/// Renders an owner-drawn Action List row with an accessible `[ON]`/`[OFF]` pill badge,
/// bold primary action label, muted secondary timing/trigger metadata, and clean selection.
pub fn draw_action_row(
    dis: &DrawItemStruct,
    pal: &ThemePalette,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_badge: HFONT,
) {
    fill_solid_rect(dis.hdc, dis.rc_item, pal.card_bg_rgb);
    let Some(raw) = read_listbox_item_text(dis.hwnd_item, dis.item_id) else {
        return;
    };
    let selected = (dis.item_state & ODS_SELECTED) != 0;
    let parsed = parse_action_row(&raw);

    let row_rect = RECT {
        left: dis.rc_item.left + 2,
        top: dis.rc_item.top + 2,
        right: dis.rc_item.right - 4,
        bottom: dis.rc_item.bottom - 2,
    };

    if selected {
        draw_rounded_box(
            dis.hdc,
            row_rect,
            8.0,
            pal.accent_subtle_rgb,
            Some(pal.accent_rgb),
        );
    } else {
        fill_solid_rect(
            dis.hdc,
            RECT {
                left: row_rect.left + 8,
                top: dis.rc_item.bottom - 1,
                right: row_rect.right - 8,
                bottom: dis.rc_item.bottom,
            },
            pal.border_subtle_rgb,
        );
    }

    // Accessible [ON]/[OFF] pill badge (dot + text, never color alone).
    let badge_rect = RECT {
        left: row_rect.left + 8,
        top: row_rect.top + 5,
        right: row_rect.left + 58,
        bottom: row_rect.bottom - 5,
    };
    let dot_rgb = if parsed.enabled {
        pal.success_dot_rgb
    } else {
        pal.idle_dot_rgb
    };
    let badge_text = if parsed.enabled { "ON" } else { "OFF" };
    draw_rounded_box(
        dis.hdc,
        badge_rect,
        6.0,
        pal.control_bg_rgb,
        Some(pal.control_border_rgb),
    );
    let badge_cy = (badge_rect.top + badge_rect.bottom) as f32 * 0.5;
    draw_filled_circle(
        dis.hdc,
        badge_rect.left as f32 + 10.0,
        badge_cy,
        3.0,
        dot_rgb,
    );

    let mut badge_w = utf16_vec(badge_text);
    let mut badge_text_rect = RECT {
        left: badge_rect.left + 17,
        top: badge_rect.top,
        right: badge_rect.right - 4,
        bottom: badge_rect.bottom,
    };

    let meta_width = if parsed.meta.is_some() { 210 } else { 0 };
    let mut primary_w = utf16_vec(parsed.primary);
    let mut primary_rect = RECT {
        left: badge_rect.right + 12,
        top: row_rect.top,
        right: row_rect.right - meta_width - 10,
        bottom: row_rect.bottom,
    };
    let primary_rgb = if parsed.enabled {
        pal.fg_rgb
    } else {
        pal.muted_fg_rgb
    };

    // SAFETY: Draws badge, primary label, and optional right-aligned metadata; restores font.
    unsafe {
        SetBkMode(dis.hdc, TRANSPARENT);

        let old_font = SelectObject(dis.hdc, HGDIOBJ(font_badge.0));
        SetTextColor(
            dis.hdc,
            COLORREF(if parsed.enabled {
                pal.fg_rgb
            } else {
                pal.muted_fg_rgb
            }),
        );
        let _ = DrawTextW(
            dis.hdc,
            &mut badge_w,
            &mut badge_text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let _ = SelectObject(dis.hdc, HGDIOBJ(font_semibold.0));
        SetTextColor(dis.hdc, COLORREF(primary_rgb));
        let _ = DrawTextW(
            dis.hdc,
            &mut primary_w,
            &mut primary_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );

        if let Some(meta) = parsed.meta {
            let mut meta_w = utf16_vec(meta);
            let mut meta_rect = RECT {
                left: row_rect.right - meta_width - 4,
                top: row_rect.top,
                right: row_rect.right - 10,
                bottom: row_rect.bottom,
            };
            let _ = SelectObject(dis.hdc, HGDIOBJ(font_regular.0));
            SetTextColor(dis.hdc, COLORREF(pal.muted_fg_rgb));
            let _ = DrawTextW(
                dis.hdc,
                &mut meta_w,
                &mut meta_rect,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }

        let _ = SelectObject(dis.hdc, old_font);
    }
}
