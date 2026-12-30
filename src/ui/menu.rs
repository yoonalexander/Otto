//! Custom anti-aliased Win32 + GDI+ right-click context menu popup.
//!
//! Replaces stock white Win32 `TrackPopupMenu` menus with a flat, monochromatic,
//! rounded popup matching Otto's Dark/Light Antigravity design system.

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, GetDC,
    GetMonitorInfoW, GetTextExtentPoint32W, HBRUSH, HFONT, HGDIOBJ, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, PostMessageW,
    RegisterClassExW, SW_SHOW, SetWindowLongPtrW, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use super::draw::{WM_MOUSELEAVE, draw_rounded_box, fill_solid_rect, utf16_vec};
use super::model::ThemePalette;

const ROW_H: i32 = 28;
const SEP_H: i32 = 9;
const PAD_Y: i32 = 6;
const MIN_MENU_W: i32 = 176;

/// Single entry inside a custom [`show_context_menu`] popup.
#[derive(Debug, Clone)]
pub struct MenuItem {
    pub label: String,
    pub command_id: usize,
    pub enabled: bool,
    pub destructive: bool,
    pub separator: bool,
}

impl MenuItem {
    pub fn action(label: impl Into<String>, command_id: usize, enabled: bool) -> Self {
        Self {
            label: label.into(),
            command_id,
            enabled,
            destructive: false,
            separator: false,
        }
    }

    pub fn destructive(label: impl Into<String>, command_id: usize, enabled: bool) -> Self {
        Self {
            label: label.into(),
            command_id,
            enabled,
            destructive: true,
            separator: false,
        }
    }

    pub fn separator() -> Self {
        Self {
            label: String::new(),
            command_id: 0,
            enabled: false,
            destructive: false,
            separator: true,
        }
    }

    fn is_selectable(&self) -> bool {
        !self.separator && self.enabled
    }

    fn height(&self) -> i32 {
        if self.separator { SEP_H } else { ROW_H }
    }
}

struct MenuState {
    owner: HWND,
    items: Vec<MenuItem>,
    hovered: Option<usize>,
    tracking_mouse: bool,
    pal: ThemePalette,
    font: HFONT,
}

impl MenuState {
    fn item_at_y(&self, y: i32) -> Option<usize> {
        let mut cur_y = PAD_Y;
        for (i, item) in self.items.iter().enumerate() {
            let h = item.height();
            if y >= cur_y && y < cur_y + h {
                return if item.is_selectable() { Some(i) } else { None };
            }
            cur_y += h;
        }
        None
    }

    fn move_hover(&mut self, forward: bool) {
        let selectable: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.is_selectable())
            .map(|(i, _)| i)
            .collect();
        if selectable.is_empty() {
            self.hovered = None;
            return;
        }
        self.hovered = match self
            .hovered
            .and_then(|h| selectable.iter().position(|&i| i == h))
        {
            Some(pos) => {
                let next = if forward {
                    (pos + 1) % selectable.len()
                } else if pos == 0 {
                    selectable.len() - 1
                } else {
                    pos - 1
                };
                Some(selectable[next])
            }
            None => Some(if forward {
                selectable[0]
            } else {
                selectable[selectable.len() - 1]
            }),
        };
    }
}

unsafe fn menu_state_mut<'a>(hwnd: HWND) -> Option<&'a mut MenuState> {
    // SAFETY: Caller guarantees `hwnd` is a live `OttoCustomContextMenu` window.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut MenuState;
    // SAFETY: Pointer remains valid until `WM_NCDESTROY` reclaims the `Box`.
    unsafe { ptr.as_mut() }
}

/// Shows a borderless, theme-matched, rounded context menu at screen coordinates `(x, y)`,
/// clamped inside the active monitor's work area. Clicking an enabled item posts
/// `WM_COMMAND(command_id, 0)` to `owner`.
pub fn show_context_menu(
    owner: HWND,
    x: i32,
    y: i32,
    items: Vec<MenuItem>,
    pal: ThemePalette,
    font: HFONT,
) {
    if items.is_empty() {
        return;
    }

    // Measure widest item label so menu never truncates unexpectedly.
    let mut max_text_w = 0i32;
    // SAFETY: Queries screen DC for text measurement and releases it immediately.
    unsafe {
        let hdc = GetDC(None);
        if !hdc.0.is_null() {
            let old_font = SelectObject(hdc, HGDIOBJ(font.0));
            for item in &items {
                if item.separator {
                    continue;
                }
                let w = utf16_vec(&item.label);
                let mut sz = SIZE::default();
                if GetTextExtentPoint32W(hdc, &w, &mut sz).as_bool() {
                    max_text_w = max_text_w.max(sz.cx);
                }
            }
            let _ = SelectObject(hdc, old_font);
            let _ = ReleaseDC(None, hdc);
        }
    }

    let menu_w = (max_text_w + 40).max(MIN_MENU_W);
    let menu_h = PAD_Y * 2 + items.iter().map(MenuItem::height).sum::<i32>();

    // Clamp menu rect into the monitor work area containing `(x, y)`.
    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    // SAFETY: Queries work area of nearest monitor to `(x, y)`.
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            work = mi.rcWork;
        }
    }
    let px = if x + menu_w <= work.right - 6 {
        x.max(work.left + 6)
    } else {
        (work.right - menu_w - 6).max(work.left + 6)
    };
    let py = if y + menu_h <= work.bottom - 6 {
        y.max(work.top + 6)
    } else {
        (y - menu_h).max(work.top + 6)
    };

    // SAFETY: Queries module instance for popup class registration.
    let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let hinstance = HINSTANCE(hmodule.0);
    let class_name: Vec<u16> = "OttoCustomContextMenu"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: Loads standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
        lpfnWndProc: Some(menu_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Safe to call repeatedly; returns 0 if already registered.
    let _ = unsafe { RegisterClassExW(&wc) };

    let empty_w: [u16; 1] = [0];
    // SAFETY: Creates top-most borderless popup menu owned by `owner`.
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(empty_w.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            px,
            py,
            menu_w,
            menu_h,
            Some(owner),
            None,
            Some(hinstance),
            None,
        )
    }) else {
        return;
    };

    let corner = DWMWCP_ROUNDSMALL;
    let disable_anim: i32 = 1;
    // SAFETY: Applies Win11 rounded corners and disables DWM open animation to avoid flash.
    unsafe {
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

    let state = Box::new(MenuState {
        owner,
        items,
        hovered: None,
        tracking_mouse: false,
        pal,
        font,
    });
    // SAFETY: Transfers ownership of `MenuState` to `GWLP_USERDATA`; freed on `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(hwnd));
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn paint_menu(hwnd: HWND, st: &MenuState) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: Pairs `BeginPaint` with `EndPaint`.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut rect = RECT::default();
    // SAFETY: Reads client area bounds.
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    // SAFETY: Double-buffered offscreen paint freed cleanly before `EndPaint`.
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));

        fill_solid_rect(mem_dc, rect, st.pal.card_bg_rgb);
        draw_rounded_box(
            mem_dc,
            rect,
            6.0,
            st.pal.card_bg_rgb,
            Some(st.pal.control_border_rgb),
        );

        SetBkMode(mem_dc, TRANSPARENT);
        let old_font = SelectObject(mem_dc, HGDIOBJ(st.font.0));
        let mut cur_y = PAD_Y;

        for (i, item) in st.items.iter().enumerate() {
            if item.separator {
                let sy = cur_y + SEP_H / 2;
                fill_solid_rect(
                    mem_dc,
                    RECT {
                        left: 8,
                        top: sy,
                        right: rect.right - 8,
                        bottom: sy + 1,
                    },
                    st.pal.border_rgb,
                );
                cur_y += SEP_H;
                continue;
            }

            let row_rc = RECT {
                left: 6,
                top: cur_y + 1,
                right: rect.right - 6,
                bottom: cur_y + ROW_H - 1,
            };
            let is_hovered = st.hovered == Some(i) && item.enabled;

            if is_hovered {
                let fill = if item.destructive {
                    st.pal.danger_bg_rgb
                } else {
                    st.pal.control_hover_rgb
                };
                draw_rounded_box(mem_dc, row_rc, 4.0, fill, None);
            }

            let fg = if !item.enabled {
                st.pal.disabled_fg_rgb
            } else if item.destructive {
                st.pal.danger_fg_rgb
            } else if is_hovered {
                st.pal.fg_rgb
            } else {
                st.pal.muted_fg_rgb
            };
            SetTextColor(mem_dc, COLORREF(fg));
            let mut text_w = utf16_vec(&item.label);
            let mut text_rc = RECT {
                left: row_rc.left + 10,
                top: row_rc.top,
                right: row_rc.right - 10,
                bottom: row_rc.bottom,
            };
            let _ = DrawTextW(
                mem_dc,
                &mut text_w,
                &mut text_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            cur_y += ROW_H;
        }

        let _ = SelectObject(mem_dc, old_font);
        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // SAFETY: Reads live `MenuState` owned by this menu window.
            if let Some(st) = unsafe { menu_state_mut(hwnd) } {
                paint_menu(hwnd, st);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Reads live `MenuState` owned by this menu window.
            if let Some(st) = unsafe { menu_state_mut(hwnd) } {
                if !st.tracking_mouse {
                    st.tracking_mouse = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: Registers one-shot `WM_MOUSELEAVE` notification.
                    let _ = unsafe { TrackMouseEvent(&mut tme) };
                }
                let next = st.item_at_y(y);
                if st.hovered != next {
                    st.hovered = next;
                    // SAFETY: Repaints hover highlight cleanly.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: Clears hover highlight when cursor leaves menu.
            if let Some(st) = unsafe { menu_state_mut(hwnd) } {
                st.tracking_mouse = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Invokes clicked enabled menu item and closes popup.
            if let Some(st) = unsafe { menu_state_mut(hwnd) }
                && let Some(idx) = st.item_at_y(y)
            {
                let cmd = st.items[idx].command_id;
                let owner = st.owner;
                unsafe {
                    let _ = PostMessageW(Some(owner), WM_COMMAND, WPARAM(cmd), LPARAM(0));
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            // SAFETY: Handles keyboard navigation (`Up`, `Down`, `Enter`, `Space`, `Esc`).
            if let Some(st) = unsafe { menu_state_mut(hwnd) } {
                if vk == VK_ESCAPE.0 {
                    let _ = unsafe { DestroyWindow(hwnd) };
                    return LRESULT(0);
                } else if vk == VK_DOWN.0 {
                    st.move_hover(true);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_UP.0 {
                    st.move_hover(false);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if (vk == VK_RETURN.0 || vk == VK_SPACE.0)
                    && let Some(idx) = st.hovered
                    && let Some(item) = st.items.get(idx)
                    && item.is_selectable()
                {
                    let cmd = item.command_id;
                    let owner = st.owner;
                    unsafe {
                        let _ = PostMessageW(Some(owner), WM_COMMAND, WPARAM(cmd), LPARAM(0));
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // SAFETY: Dismisses menu immediately when clicking outside.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims heap `MenuState` and clears `GWLP_USERDATA`.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut MenuState;
            if !ptr.is_null() {
                // SAFETY: Pointer came from `Box::into_raw` in `show_context_menu`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
