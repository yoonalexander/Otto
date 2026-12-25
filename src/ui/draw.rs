//! Native Win32 GDI custom-painting and owner-draw component library.
//!
//! Renders Otto's rounded buttons, status pill badge, profile sidebar pills,
//! structured action rows, card surfaces, live RGB color swatch, and DWM
//! immersive dark/light title bar. All GDI handles created here are paired with
//! `SelectObject` restoration and `DeleteObject` before returning (zero leaks).
//! Hover tracking uses `WM_MOUSEMOVE` + `TrackMouseEvent(TME_LEAVE)` (zero timers).

use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CreatePen, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, Ellipse, FillRect, HDC, HFONT, HGDIOBJ,
    InvalidateRect, PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWLP_WNDPROC, GetPropW, GetWindowTextW, RemovePropW, SendMessageW, SetPropW,
    SetWindowLongPtrW, WM_MOUSEMOVE, WM_NCDESTROY, WNDPROC,
};
use windows::core::PCWSTR;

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
pub const ACTION_ROW_HEIGHT: i32 = 34;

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
    bottom: 516,
};

pub const LOG_CARD_RECT: RECT = RECT {
    left: CANVAS_LEFT,
    top: 528,
    right: CANVAS_LEFT + CANVAS_WIDTH,
    bottom: 690,
};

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

fn utf16_vec(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Enables or disables the Windows 10/11 immersive dark title bar via DWM.
pub fn apply_dwm_dark_mode(hwnd: HWND, dark: bool) {
    let val: i32 = i32::from(dark);
    let ptr = (&raw const val).cast();
    let size = std::mem::size_of::<i32>() as u32;
    // SAFETY: `hwnd` is a valid top-level window and `val` is a valid stack `BOOL`/`i32`
    // matching `DWMWA_USE_IMMERSIVE_DARK_MODE` (attribute 20, fallback 19 on older Win10).
    let res = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) };
    if res.is_err() {
        // SAFETY: Legacy Win10 1903/1909 attribute ID 19 with identical `i32` payload.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(19), ptr, size) };
    }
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

/// Subclasses an owner-draw button for lightweight `WM_MOUSEMOVE` / `WM_MOUSELEAVE` hover state.
pub fn install_button_hover(btn: HWND) {
    if btn.0.is_null() {
        return;
    }
    // SAFETY: Replaces the button's WNDPROC on the UI thread and stores the previous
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

/// Returns `true` while the pointer is hovering over a subclassed button.
pub fn is_button_hovered(btn: HWND) -> bool {
    // SAFETY: Reads the boolean hover flag property from a valid button HWND.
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
        // SAFETY: `orig_raw` was returned by `SetWindowLongPtrW(GWLP_WNDPROC)` for this button.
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
            // SAFETY: Clears hover flag and repaints button cleanly.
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

    // SAFETY: Forwards message to the original button WNDPROC.
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

/// Draws a rounded rectangle with solid fill and optional 1px hairline border.
/// Guarantees every created GDI brush/pen is restored and deleted.
pub fn draw_rounded_box(hdc: HDC, rect: RECT, radius: i32, fill_rgb: u32, border_rgb: Option<u32>) {
    let pen_rgb = border_rgb.unwrap_or(fill_rgb);
    // SAFETY: Creates temporary solid brush and 1px pen, selects them into `hdc`,
    // draws `RoundRect`, restores previous GDI objects, and deletes our temporary handles.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(fill_rgb));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(pen_rgb));
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius,
            radius,
        );
        let _ = SelectObject(hdc, old_brush);
        let _ = SelectObject(hdc, old_pen);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

/// Draws a filled circle centered at `(cx, cy)` with radius `r`.
pub fn draw_filled_circle(hdc: HDC, cx: i32, cy: i32, r: i32, fill_rgb: u32) {
    // SAFETY: Creates temporary solid brush and matching pen, draws `Ellipse`,
    // restores previous GDI objects, and deletes both temporary handles.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(fill_rgb));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(fill_rgb));
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        let _ = Ellipse(hdc, cx - r, cy - r, cx + r, cy + r);
        let _ = SelectObject(hdc, old_brush);
        let _ = SelectObject(hdc, old_pen);
        let _ = DeleteObject(HGDIOBJ(brush.0));
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

/// Fills a rectangle with a single solid color without leaking the temporary brush.
fn fill_solid_rect(hdc: HDC, rect: RECT, fill_rgb: u32) {
    // SAFETY: Creates temporary solid brush, fills `rect`, and immediately deletes it.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(fill_rgb));
        let _ = FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

/// Paints the entire 2-column workspace chrome: sidebar, divider, canvas, brand mark,
/// elevated rounded cards, inner divider, and the live Pixel Color RGB swatch.
pub fn paint_workspace_chrome(
    hdc: HDC,
    client: RECT,
    pal: &ThemePalette,
    pixel_color: Option<RgbColor>,
    log_visible: bool,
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
    fill_solid_rect(hdc, divider_rect, pal.border_rgb);
    fill_solid_rect(hdc, main_rect, pal.bg_rgb);

    // Brand mark: crisp warm-amber rounded square with dark inner core.
    let mark_rect = RECT {
        left: 16,
        top: 19,
        right: 36,
        bottom: 39,
    };
    draw_rounded_box(hdc, mark_rect, 6, pal.accent_rgb, None);
    draw_filled_circle(hdc, 26, 29, 3, pal.accent_fg_rgb);

    // Sidebar Active Guards card + subtle internal dividers.
    draw_rounded_box(
        hdc,
        GUARDS_CARD_RECT,
        10,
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
                5,
                rgb(c.r, c.g, c.b),
                Some(pal.fg_rgb),
            );
        }
        None => {
            draw_rounded_box(
                hdc,
                PIXEL_SWATCH_RECT,
                5,
                pal.control_bg_rgb,
                Some(pal.border_rgb),
            );
        }
    }

    // Main canvas rounded cards: Actions, Action Editor + Run Options, and Activity Log.
    draw_rounded_box(
        hdc,
        ACTIONS_CARD_RECT,
        10,
        pal.card_bg_rgb,
        Some(pal.border_rgb),
    );
    draw_rounded_box(
        hdc,
        EDITOR_CARD_RECT,
        10,
        pal.card_bg_rgb,
        Some(pal.border_rgb),
    );
    // Subtle internal divider separating Action Editor from Run Options strip.
    fill_solid_rect(
        hdc,
        RECT {
            left: EDITOR_CARD_RECT.left + 14,
            top: 462,
            right: EDITOR_CARD_RECT.right - 14,
            bottom: 463,
        },
        pal.border_subtle_rgb,
    );

    let log_card = if log_visible {
        LOG_CARD_RECT
    } else {
        RECT {
            bottom: LOG_CARD_RECT.top + 38,
            ..LOG_CARD_RECT
        }
    };
    draw_rounded_box(hdc, log_card, 10, pal.card_bg_rgb, Some(pal.border_rgb));
}

/// Renders an owner-drawn rounded button (`BS_OWNERDRAW`) with clear visual hierarchy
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

    // Clear corner pixels with the exact parent surface behind the button.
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
                let border = if focused {
                    Some(pal.fg_rgb)
                } else {
                    Some(fill)
                };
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
                    Some(pal.border_rgb)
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
                    Some(pal.border_rgb)
                } else {
                    Some(pal.border_subtle_rgb)
                };
                (fill, border, pal.fg_rgb)
            }
        }
    };

    let radius = if (dis.rc_item.bottom - dis.rc_item.top) <= 24 {
        6
    } else {
        8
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

    let pill_rect = RECT {
        left: dis.rc_item.left,
        top: dis.rc_item.top,
        right: dis.rc_item.right,
        bottom: dis.rc_item.bottom,
    };
    draw_rounded_box(dis.hdc, pill_rect, 12, pal.card_bg_rgb, Some(border_rgb));

    let cy = (pill_rect.top + pill_rect.bottom) / 2;
    draw_filled_circle(dis.hdc, pill_rect.left + 12, cy, 4, dot_rgb);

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

/// Renders an owner-drawn sidebar Profile List row with a rounded pill active highlight.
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
            7,
            pal.accent_subtle_rgb,
            Some(pal.accent_rgb),
        );
        let cy = (pill.top + pill.bottom) / 2;
        draw_filled_circle(dis.hdc, pill.left + 11, cy, 3, pal.accent_rgb);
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
            7,
            pal.accent_subtle_rgb,
            Some(pal.accent_rgb),
        );
    } else {
        // Subtle hairline divider at bottom of unselected rows.
        fill_solid_rect(
            dis.hdc,
            RECT {
                left: row_rect.left + 6,
                top: dis.rc_item.bottom - 1,
                right: row_rect.right - 6,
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
        6,
        pal.control_bg_rgb,
        Some(pal.border_rgb),
    );
    let badge_cy = (badge_rect.top + badge_rect.bottom) / 2;
    draw_filled_circle(dis.hdc, badge_rect.left + 10, badge_cy, 3, dot_rgb);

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
