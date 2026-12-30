//! Custom anti-aliased Win32 + GDI+ dropdown component.
//!
//! Replaces stock Win32 `COMBOBOX` controls with flat rounded trigger fields and a
//! borderless, double-buffered, mouse-wheel-scrollable, keyboard-accessible popup
//! list that matches Otto's Dark/Light Antigravity theme seamlessly.

use std::collections::HashMap;
use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    GetTextExtentPoint32W, HBRUSH, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GWLP_USERDATA, GetClientRect, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, IDC_ARROW,
    KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SM_CYSCREEN, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use super::draw::{draw_checkmark, draw_rounded_box, draw_search_icon, fill_solid_rect, utf16_vec};
use super::model::ThemePalette;

/// Posted to the main window when the user selects an item in a custom dropdown popup.
/// `wparam` = control ID, `lparam` = selected 0-based index.
pub const WM_DROPDOWN_PICK: u32 = WM_APP + 3;

/// Posted to the main window when a custom dropdown popup closes without selection.
/// `wparam` = control ID.
pub const WM_DROPDOWN_CLOSED: u32 = WM_APP + 4;

const ROW_H: i32 = 28;
const PAD_Y: i32 = 6;
const SEARCH_HDR_H: i32 = 34;
const MAX_VISIBLE_ROWS: usize = 10;
const MAX_QUERY_CHARS: usize = 48;
const TIMER_REVEAL: usize = 1;
const REVEAL_DURATION_SECS: f32 = 0.09;

/// Filters dropdown items by case-insensitive substring match against `query`,
/// returning original 0-based indices into `items`.
pub fn filter_dropdown_indices(items: &[String], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..items.len()).collect();
    }
    items
        .iter()
        .enumerate()
        .filter(|(_, label)| label.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect()
}

struct DropdownEntry {
    hwnd: HWND,
    items: Vec<String>,
    selected: usize,
    searchable: bool,
}

/// Manages all custom dropdown controls belonging to a window.
#[derive(Default)]
pub struct DropdownRegistry {
    entries: HashMap<usize, DropdownEntry>,
    open_id: Option<usize>,
}

impl DropdownRegistry {
    pub fn register(&mut self, id: usize, hwnd: HWND, items: Vec<String>, selected: usize) {
        let clamped = if items.is_empty() {
            0
        } else {
            selected.min(items.len() - 1)
        };
        self.entries.insert(
            id,
            DropdownEntry {
                hwnd,
                items,
                selected: clamped,
                searchable: false,
            },
        );
    }

    /// Enables or disables the filter-as-you-type search header for a registered dropdown.
    pub fn set_searchable(&mut self, id: usize, enabled: bool) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.searchable = enabled;
        }
    }

    pub fn contains(&self, id: usize) -> bool {
        self.entries.contains_key(&id)
    }

    pub fn is_open(&self, id: usize) -> bool {
        self.open_id == Some(id)
    }

    pub fn clear_open(&mut self, id: usize) {
        if self.open_id == Some(id) {
            self.open_id = None;
            if let Some(entry) = self.entries.get(&id) {
                // SAFETY: Repaints the closed dropdown trigger field cleanly.
                let _ = unsafe { InvalidateRect(Some(entry.hwnd), None, false) };
            }
        }
    }

    pub fn selected(&self, id: usize) -> usize {
        self.entries.get(&id).map_or(0, |e| e.selected)
    }

    pub fn selected_label(&self, id: usize) -> &str {
        self.entries
            .get(&id)
            .and_then(|e| e.items.get(e.selected))
            .map_or("", String::as_str)
    }

    pub fn hwnd(&self, id: usize) -> Option<HWND> {
        self.entries.get(&id).map(|e| e.hwnd)
    }

    pub fn set_selected(&mut self, id: usize, index: usize) {
        if let Some(entry) = self.entries.get_mut(&id) {
            let clamped = if entry.items.is_empty() {
                0
            } else {
                index.min(entry.items.len() - 1)
            };
            entry.selected = clamped;
            // SAFETY: Repaints the trigger field with the updated selection text.
            let _ = unsafe { InvalidateRect(Some(entry.hwnd), None, false) };
        }
    }

    /// Opens the borderless custom popup menu anchored to the dropdown trigger button.
    pub fn open_popup(
        &mut self,
        owner: HWND,
        id: usize,
        pal: ThemePalette,
        font_regular: HFONT,
        font_semibold: HFONT,
    ) {
        let Some(entry) = self.entries.get(&id) else {
            return;
        };
        if entry.items.is_empty() {
            return;
        }
        self.open_id = Some(id);
        // SAFETY: Repaints trigger button to show active/open accent border.
        let _ = unsafe { InvalidateRect(Some(entry.hwnd), None, false) };

        let mut anchor = RECT::default();
        // SAFETY: Reads screen coordinates of the trigger field.
        if unsafe { GetWindowRect(entry.hwnd, &mut anchor) }.is_err() {
            self.open_id = None;
            return;
        }

        let visible_rows = entry.items.len().min(MAX_VISIBLE_ROWS);
        let search_h = if entry.searchable { SEARCH_HDR_H } else { 0 };
        let min_w = if entry.searchable { 176 } else { 120 };
        let popup_w = (anchor.right - anchor.left).max(min_w);
        let popup_h = search_h + (visible_rows as i32) * ROW_H + PAD_Y * 2;

        // SAFETY: Queries primary screen height to flip popup above anchor when near bottom.
        let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
        let x = anchor.left;
        let y = if anchor.bottom + 4 + popup_h <= screen_h - 12 {
            anchor.bottom + 4
        } else {
            (anchor.top - 4 - popup_h).max(8)
        };

        let initial_scroll = if entry.selected >= visible_rows {
            entry.selected + 1 - visible_rows
        } else {
            0
        };

        // SAFETY: Queries module instance for popup class registration.
        let Ok(hmodule) = (unsafe { GetModuleHandleW(None) }) else {
            self.open_id = None;
            return;
        };
        let hinstance = HINSTANCE(hmodule.0);
        let class_name: Vec<u16> = "OttoCustomDropdownPopup"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: Loads standard arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Registers popup class (harmless if already registered on subsequent opens).
        let _ = unsafe { RegisterClassExW(&wc) };

        let start_h = ((popup_h as f32) * 0.45)
            .round()
            .max((search_h + 24) as f32) as i32;
        let initial_filtered: Vec<usize> = (0..entry.items.len()).collect();
        let popup_state = Box::new(PopupState {
            owner,
            control_id: id,
            items: entry.items.clone(),
            filtered: initial_filtered,
            searchable: entry.searchable,
            query: String::new(),
            selected: entry.selected,
            hovered: entry.selected,
            scroll_offset: initial_scroll,
            visible_rows,
            pal,
            font_regular,
            font_semibold,
            picked: false,
            popup_w,
            target_h: popup_h,
            start_h,
            reveal_start: Instant::now(),
        });

        let empty_w: [u16; 1] = [0];
        // SAFETY: Creates top-most borderless tool popup window owned by `owner`.
        let Ok(popup_hwnd) = (unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(empty_w.as_ptr()),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                popup_w,
                start_h,
                Some(owner),
                None,
                Some(hinstance),
                None,
            )
        }) else {
            self.open_id = None;
            return;
        };

        let corner = DWMWCP_ROUNDSMALL;
        // SAFETY: Applies crisp Win11 rounded corners to the popup window.
        let _ = unsafe {
            DwmSetWindowAttribute(
                popup_hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner).cast(),
                std::mem::size_of_val(&corner) as u32,
            )
        };

        let raw_ptr = Box::into_raw(popup_state) as isize;
        // SAFETY: Transfers ownership of `PopupState` to `GWLP_USERDATA`; starts short 90ms
        // reveal timer that kills itself on completion.
        unsafe {
            SetWindowLongPtrW(popup_hwnd, GWLP_USERDATA, raw_ptr);
            let _ = ShowWindow(popup_hwnd, SW_SHOW);
            let _ = SetFocus(Some(popup_hwnd));
            let _ = SetTimer(Some(popup_hwnd), TIMER_REVEAL, 10, None);
        }
    }
}

struct PopupState {
    owner: HWND,
    control_id: usize,
    items: Vec<String>,
    filtered: Vec<usize>,
    searchable: bool,
    query: String,
    selected: usize,
    /// Highlighted index inside `filtered` (`0..filtered.len()`).
    hovered: usize,
    scroll_offset: usize,
    visible_rows: usize,
    pal: ThemePalette,
    font_regular: HFONT,
    font_semibold: HFONT,
    picked: bool,
    popup_w: i32,
    target_h: i32,
    start_h: i32,
    reveal_start: Instant,
}

impl PopupState {
    fn list_top(&self) -> i32 {
        if self.searchable {
            SEARCH_HDR_H + PAD_Y
        } else {
            PAD_Y
        }
    }

    fn max_scroll(&self) -> usize {
        self.filtered.len().saturating_sub(self.visible_rows)
    }

    fn ensure_hovered_visible(&mut self) {
        if self.filtered.is_empty() {
            self.hovered = 0;
            self.scroll_offset = 0;
            return;
        }
        if self.hovered < self.scroll_offset {
            self.scroll_offset = self.hovered;
        } else if self.hovered >= self.scroll_offset + self.visible_rows {
            self.scroll_offset = self.hovered + 1 - self.visible_rows;
        }
        self.scroll_offset = self.scroll_offset.min(self.max_scroll());
    }

    fn apply_filter(&mut self) {
        self.filtered = filter_dropdown_indices(&self.items, &self.query);
        if self.query.trim().is_empty() {
            self.hovered = self.selected.min(self.filtered.len().saturating_sub(1));
            self.scroll_offset = 0;
            self.ensure_hovered_visible();
        } else {
            self.hovered = 0;
            self.scroll_offset = 0;
        }
    }
}

unsafe fn popup_state_mut<'a>(hwnd: HWND) -> Option<&'a mut PopupState> {
    // SAFETY: Caller guarantees `hwnd` is a live `OttoCustomDropdownPopup` window.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PopupState;
    // SAFETY: Pointer remains valid until `WM_NCDESTROY` reclaims the `Box`.
    unsafe { ptr.as_mut() }
}

fn paint_popup(hwnd: HWND, st: &PopupState) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: Pairs `BeginPaint` with `EndPaint` for `WM_PAINT`.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut rect = RECT::default();
    // SAFETY: Queries client area dimensions of the popup window.
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    // Double-buffered offscreen DC to guarantee zero flicker while typing or scrolling.
    // SAFETY: Creates compatible memory DC and bitmap, paints into them, blits to `hdc`,
    // then restores and deletes all temporary GDI objects.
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

        // Optional filter-as-you-type search header at top of popup.
        if st.searchable {
            let search_rect = RECT {
                left: 6,
                top: 6,
                right: rect.right - 6,
                bottom: SEARCH_HDR_H - 4,
            };
            draw_rounded_box(
                mem_dc,
                search_rect,
                4.0,
                st.pal.control_bg_rgb,
                Some(st.pal.control_border_rgb),
            );
            let icon_cy = (search_rect.top + search_rect.bottom) as f32 * 0.5;
            draw_search_icon(
                mem_dc,
                search_rect.left as f32 + 11.5,
                icon_cy,
                st.pal.muted_fg_rgb,
            );

            let text_left = search_rect.left + 23;
            let text_right = (search_rect.right - 8).max(text_left + 8);
            let old_font = SelectObject(mem_dc, HGDIOBJ(st.font_regular.0));
            let mut text_rect = RECT {
                left: text_left,
                top: search_rect.top,
                right: text_right,
                bottom: search_rect.bottom,
            };
            if st.query.is_empty() {
                let mut ph = utf16_vec("Search keys\u{2026}");
                SetTextColor(mem_dc, COLORREF(st.pal.disabled_fg_rgb));
                let _ = DrawTextW(
                    mem_dc,
                    &mut ph,
                    &mut text_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                // Crisp non-blinking caret at start of empty query.
                fill_solid_rect(
                    mem_dc,
                    RECT {
                        left: text_left,
                        top: search_rect.top + 5,
                        right: text_left + 1,
                        bottom: search_rect.bottom - 5,
                    },
                    st.pal.accent_rgb,
                );
            } else {
                let mut q_w = utf16_vec(&st.query);
                SetTextColor(mem_dc, COLORREF(st.pal.fg_rgb));
                let _ = DrawTextW(
                    mem_dc,
                    &mut q_w,
                    &mut text_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                let mut sz = SIZE::default();
                let _ = GetTextExtentPoint32W(mem_dc, &q_w, &mut sz);
                let caret_x = (text_left + sz.cx + 1).min(text_right);
                fill_solid_rect(
                    mem_dc,
                    RECT {
                        left: caret_x,
                        top: search_rect.top + 5,
                        right: caret_x + 1,
                        bottom: search_rect.bottom - 5,
                    },
                    st.pal.accent_rgb,
                );
            }
            let _ = SelectObject(mem_dc, old_font);

            // Subtle 1px hairline divider beneath search header.
            fill_solid_rect(
                mem_dc,
                RECT {
                    left: 1,
                    top: SEARCH_HDR_H,
                    right: rect.right - 1,
                    bottom: SEARCH_HDR_H + 1,
                },
                st.pal.border_rgb,
            );
        }

        let list_top = st.list_top();
        let has_scroll = st.filtered.len() > st.visible_rows;
        let content_right = if has_scroll {
            rect.right - 12
        } else {
            rect.right - 6
        };

        if st.filtered.is_empty() {
            let mut empty_rc = RECT {
                left: 8,
                top: list_top,
                right: rect.right - 8,
                bottom: (rect.bottom - PAD_Y).max(list_top + ROW_H),
            };
            let mut empty_w = utf16_vec("No matching keys");
            let old_font = SelectObject(mem_dc, HGDIOBJ(st.font_regular.0));
            SetTextColor(mem_dc, COLORREF(st.pal.disabled_fg_rgb));
            let _ = DrawTextW(
                mem_dc,
                &mut empty_w,
                &mut empty_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(mem_dc, old_font);
        } else {
            for slot in 0..st.visible_rows {
                let f_idx = st.scroll_offset + slot;
                let Some(&orig_idx) = st.filtered.get(f_idx) else {
                    break;
                };
                let Some(label) = st.items.get(orig_idx) else {
                    break;
                };
                let top = list_top + (slot as i32) * ROW_H;
                let row_rect = RECT {
                    left: 6,
                    top: top + 1,
                    right: content_right,
                    bottom: top + ROW_H - 1,
                };
                let is_selected = orig_idx == st.selected;
                let is_hovered = f_idx == st.hovered;

                if is_selected {
                    draw_rounded_box(mem_dc, row_rect, 4.0, st.pal.row_selected_rgb, None);
                } else if is_hovered {
                    draw_rounded_box(mem_dc, row_rect, 4.0, st.pal.control_hover_rgb, None);
                }

                let mut text_w = utf16_vec(label);
                let mut text_rect = RECT {
                    left: row_rect.left + 10,
                    top: row_rect.top,
                    right: row_rect.right - if is_selected { 24 } else { 8 },
                    bottom: row_rect.bottom,
                };
                let font = if is_selected {
                    st.font_semibold
                } else {
                    st.font_regular
                };
                let old_font = SelectObject(mem_dc, HGDIOBJ(font.0));
                SetTextColor(
                    mem_dc,
                    COLORREF(if is_selected || is_hovered {
                        st.pal.fg_rgb
                    } else {
                        st.pal.muted_fg_rgb
                    }),
                );
                let _ = DrawTextW(
                    mem_dc,
                    &mut text_w,
                    &mut text_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                let _ = SelectObject(mem_dc, old_font);

                if is_selected {
                    let cy = (row_rect.top + row_rect.bottom) as f32 * 0.5;
                    draw_checkmark(mem_dc, row_rect.right as f32 - 12.0, cy, st.pal.accent_rgb);
                }
            }
        }

        // Subtle rounded scrollbar thumb for long filtered lists.
        if has_scroll {
            let track_top = list_top + 2;
            let track_h = (rect.bottom - track_top - PAD_Y - 2).max(16);
            let thumb_h = ((track_h as usize * st.visible_rows) / st.filtered.len()).max(20) as i32;
            let max_s = st.max_scroll().max(1);
            let thumb_y =
                track_top + ((track_h - thumb_h) * (st.scroll_offset as i32)) / (max_s as i32);
            let thumb_rect = RECT {
                left: rect.right - 9,
                top: thumb_y,
                right: rect.right - 4,
                bottom: thumb_y + thumb_h,
            };
            draw_rounded_box(mem_dc, thumb_rect, 2.5, st.pal.scrollbar_thumb_rgb, None);
        }

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == TIMER_REVEAL => {
            // SAFETY: Advances short 90ms ease-out height reveal and kills timer immediately when done.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                let t = (st.reveal_start.elapsed().as_secs_f32() / REVEAL_DURATION_SECS).min(1.0);
                let ease = 1.0 - (1.0 - t).powi(4);
                let cur_h =
                    st.start_h + (((st.target_h - st.start_h) as f32) * ease).round() as i32;
                // SAFETY: Resizes popup smoothly without stealing focus or z-order.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        st.popup_w,
                        cur_h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                // SAFETY: Repaints revealed rows.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                if t >= 1.0 {
                    // SAFETY: Kills transient animation timer immediately on completion (zero idle CPU).
                    let _ = unsafe { KillTimer(Some(hwnd), TIMER_REVEAL) };
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                paint_popup(hwnd, st);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                let list_top = st.list_top();
                if y >= list_top {
                    let slot = ((y - list_top) / ROW_H) as usize;
                    let f_idx = st.scroll_offset + slot;
                    if slot < st.visible_rows && f_idx < st.filtered.len() && st.hovered != f_idx {
                        st.hovered = f_idx;
                        // SAFETY: Repaints popup cleanly on hover row change.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                let step = 3usize;
                let prev = st.scroll_offset;
                if delta > 0 {
                    st.scroll_offset = st.scroll_offset.saturating_sub(step);
                } else if delta < 0 {
                    st.scroll_offset = (st.scroll_offset + step).min(st.max_scroll());
                }
                if st.scroll_offset != prev {
                    // SAFETY: Repaints scrolled items.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                let list_top = st.list_top();
                if y >= list_top {
                    let slot = ((y - list_top) / ROW_H) as usize;
                    let f_idx = st.scroll_offset + slot;
                    if slot < st.visible_rows
                        && let Some(&orig_idx) = st.filtered.get(f_idx)
                    {
                        st.picked = true;
                        let owner = st.owner;
                        let ctrl_id = st.control_id;
                        // SAFETY: Posts original selected index to owner and destroys popup.
                        unsafe {
                            let _ = PostMessageW(
                                Some(owner),
                                WM_DROPDOWN_PICK,
                                WPARAM(ctrl_id),
                                LPARAM(orig_idx as isize),
                            );
                            let _ = DestroyWindow(hwnd);
                        }
                        return LRESULT(0);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) }
                && st.searchable
                && let Some(ch) = char::from_u32(wparam.0 as u32)
                && !ch.is_control()
                && st.query.chars().count() < MAX_QUERY_CHARS
            {
                st.query.push(ch);
                st.apply_filter();
                // SAFETY: Repaints search query and filtered items.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            // SAFETY: Reads live `PopupState` owned by this popup window.
            if let Some(st) = unsafe { popup_state_mut(hwnd) } {
                if vk == VK_ESCAPE.0 {
                    if st.searchable && !st.query.is_empty() {
                        st.query.clear();
                        st.apply_filter();
                        // SAFETY: Repaints cleared search query and full list.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                        return LRESULT(0);
                    }
                    // SAFETY: Destroys popup on Escape.
                    let _ = unsafe { DestroyWindow(hwnd) };
                    return LRESULT(0);
                } else if vk == VK_BACK.0 && st.searchable {
                    if !st.query.is_empty() {
                        // SAFETY: Queries Ctrl key state for Ctrl+Backspace query clear.
                        let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                        if ctrl_down {
                            st.query.clear();
                        } else {
                            st.query.pop();
                        }
                        st.apply_filter();
                        // SAFETY: Repaints updated search query and filtered items.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                    return LRESULT(0);
                } else if vk == VK_RETURN.0 || (vk == VK_SPACE.0 && !st.searchable) {
                    if let Some(&orig_idx) = st.filtered.get(st.hovered) {
                        st.picked = true;
                        let owner = st.owner;
                        let ctrl_id = st.control_id;
                        // SAFETY: Posts original item index to owner and destroys popup.
                        unsafe {
                            let _ = PostMessageW(
                                Some(owner),
                                WM_DROPDOWN_PICK,
                                WPARAM(ctrl_id),
                                LPARAM(orig_idx as isize),
                            );
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    return LRESULT(0);
                } else if vk == VK_UP.0 {
                    st.hovered = st.hovered.saturating_sub(1);
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after keyboard navigation.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_DOWN.0 {
                    st.hovered = (st.hovered + 1).min(st.filtered.len().saturating_sub(1));
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after keyboard navigation.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_PRIOR.0 {
                    st.hovered = st.hovered.saturating_sub(st.visible_rows);
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after PageUp.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_NEXT.0 {
                    st.hovered =
                        (st.hovered + st.visible_rows).min(st.filtered.len().saturating_sub(1));
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after PageDown.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_HOME.0 {
                    st.hovered = 0;
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after Home.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                } else if vk == VK_END.0 {
                    st.hovered = st.filtered.len().saturating_sub(1);
                    st.ensure_hovered_visible();
                    // SAFETY: Repaints after End.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // SAFETY: Dismisses popup cleanly when user clicks outside.
                let _ = unsafe { DestroyWindow(hwnd) };
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Ensures reveal timer is killed if popup closes mid-animation.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_REVEAL) };
            // SAFETY: Reclaims the `Box<PopupState>` stored in `GWLP_USERDATA` and clears the slot.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut PopupState;
            if !ptr.is_null() {
                // SAFETY: `ptr` came from `Box::into_raw` when creating this popup.
                let boxed = unsafe { Box::from_raw(ptr) };
                if !boxed.picked {
                    // SAFETY: Notifies owner that popup closed without a selection.
                    let _ = unsafe {
                        PostMessageW(
                            Some(boxed.owner),
                            WM_DROPDOWN_CLOSED,
                            WPARAM(boxed.control_id),
                            LPARAM(0),
                        )
                    };
                }
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to the default Win32 window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::filter_dropdown_indices;

    #[test]
    fn empty_or_whitespace_query_returns_all_indices_in_order() {
        let items: Vec<String> = ["Space", "Enter", "F12", "Left Ctrl"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(filter_dropdown_indices(&items, ""), vec![0, 1, 2, 3]);
        assert_eq!(filter_dropdown_indices(&items, "   "), vec![0, 1, 2, 3]);
    }

    #[test]
    fn case_insensitive_substring_preserves_original_indices() {
        let items: Vec<String> = ["Space", "F1", "F10", "F12", "Left Ctrl", "Right Ctrl"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(filter_dropdown_indices(&items, "ctrl"), vec![4, 5]);
        assert_eq!(filter_dropdown_indices(&items, "F1"), vec![1, 2, 3]);
        assert_eq!(filter_dropdown_indices(&items, "SPACE"), vec![0]);
    }

    #[test]
    fn no_matches_returns_empty_vec() {
        let items: Vec<String> = ["Space", "Enter", "Tab"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(filter_dropdown_indices(&items, "numpad").is_empty());
    }
}
