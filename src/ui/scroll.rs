//! Custom double-buffered Win32 + GDI+ scrollable list and monospace log views.
//!
//! Eliminates native white Windows scrollbars completely by rendering a sleek
//! `5px`-wide anti-aliased rounded thumb over a transparent/matching track with
//! mouse-wheel scrolling, thumb dragging, hover brightening, and keyboard navigation.

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    HBRUSH, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HMENU, IDC_ARROW, LoadCursorW, PostMessageW, RegisterClassExW,
    SetWindowLongPtrW, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use super::draw::{
    WM_MOUSELEAVE, draw_filled_circle, draw_rounded_box, fill_solid_rect, utf16_vec,
};
use super::model::{ThemePalette, infer_action_category, parse_action_row, strip_action_number};

/// Posted to parent when selection changes in a [`CustomListView`].
/// `wparam` = control ID, `lparam` = selected 0-based index.
pub const WM_LIST_SELCHANGE: u32 = WM_APP + 5;

/// Posted to parent when a row drag-and-drop reorder finishes in a reorderable [`CustomListView`].
/// `wparam` = `from_index`, `lparam` = `to_index`.
/// Uses `WM_APP + 8` because `WM_APP + 6` and `WM_APP + 7` are used by tooltip messages in `draw.rs`.
pub const WM_LIST_REORDER: u32 = WM_APP + 8;

/// Posted to parent when the user right-clicks inside a [`CustomListView`].
/// `wparam` = control ID, `lparam` = clicked 0-based row index or `-1` if empty area.
pub const WM_LIST_RCLICK: u32 = WM_APP + 9;

const DRAG_THRESHOLD_PX: i32 = 5;

const SCROLLBAR_W: i32 = 5;
const SCROLLBAR_MARGIN: i32 = 4;
const SCROLLBAR_HIT_W: i32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Profiles,
    Actions,
}

impl ListKind {
    const fn row_height(self) -> i32 {
        match self {
            ListKind::Profiles => 28,
            ListKind::Actions => 46,
        }
    }
}

struct CustomListState {
    owner: HWND,
    control_id: usize,
    kind: ListKind,
    items: Vec<String>,
    selected: Option<usize>,
    hovered: Option<usize>,
    scroll_y: i32,
    sb_hovered: bool,
    sb_dragging: bool,
    sb_drag_start_y: i32,
    sb_drag_start_scroll: i32,
    reorderable: bool,
    drag_from: Option<usize>,
    drag_start_y: i32,
    dragging: bool,
    drop_slot: Option<usize>,
    tracking_mouse: bool,
    pal: ThemePalette,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_small: HFONT,
}

impl CustomListState {
    fn content_height(&self) -> i32 {
        (self.items.len() as i32) * self.kind.row_height()
    }

    fn max_scroll(&self, client_h: i32) -> i32 {
        (self.content_height() - client_h).max(0)
    }

    fn clamp_scroll(&mut self, client_h: i32) {
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll(client_h));
    }

    fn ensure_visible(&mut self, idx: usize, client_h: i32) {
        let rh = self.kind.row_height();
        let top = (idx as i32) * rh;
        let bot = top + rh;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if bot > self.scroll_y + client_h {
            self.scroll_y = bot - client_h;
        }
        self.clamp_scroll(client_h);
    }

    fn thumb_rect(&self, client: RECT) -> Option<RECT> {
        let ch = client.bottom - client.top;
        let total = self.content_height();
        if total <= ch || ch <= 16 {
            return None;
        }
        let track_h = ch - 8;
        let thumb_h = ((track_h as i64 * ch as i64) / total as i64).max(24) as i32;
        let max_s = (total - ch).max(1);
        let thumb_y =
            4 + (((track_h - thumb_h) as i64 * self.scroll_y as i64) / max_s as i64) as i32;
        Some(RECT {
            left: client.right - SCROLLBAR_W - SCROLLBAR_MARGIN,
            top: thumb_y,
            right: client.right - SCROLLBAR_MARGIN,
            bottom: thumb_y + thumb_h,
        })
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Creates a borderless custom-painted scrollable list view (zero native scrollbars).
#[allow(clippy::too_many_arguments)]
pub fn create_custom_list(
    parent: HWND,
    hinstance: HINSTANCE,
    id: usize,
    kind: ListKind,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pal: ThemePalette,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_small: HFONT,
) -> HWND {
    let cls = wide("OttoCustomListView");
    // SAFETY: Loads standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(list_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Registers list window class (harmless if already registered).
    let _ = unsafe { RegisterClassExW(&wc) };

    let empty: [u16; 1] = [0];
    // SAFETY: Creates child custom list window owned by `parent`.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls.as_ptr()),
            PCWSTR(empty.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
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

    let state = Box::new(CustomListState {
        owner: parent,
        control_id: id,
        kind,
        items: Vec::new(),
        selected: None,
        hovered: None,
        scroll_y: 0,
        sb_hovered: false,
        sb_dragging: false,
        sb_drag_start_y: 0,
        sb_drag_start_scroll: 0,
        reorderable: false,
        drag_from: None,
        drag_start_y: 0,
        dragging: false,
        drop_slot: None,
        tracking_mouse: false,
        pal,
        font_regular,
        font_semibold,
        font_small,
    });
    // SAFETY: Stores owned `Box<CustomListState>` in `GWLP_USERDATA`; reclaimed in `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
    }
    hwnd
}

unsafe fn list_state_mut<'a>(hwnd: HWND) -> Option<&'a mut CustomListState> {
    // SAFETY: Caller guarantees `hwnd` is a valid `OttoCustomListView`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut CustomListState;
    // SAFETY: Pointer stays valid until `WM_NCDESTROY`.
    unsafe { ptr.as_mut() }
}

pub fn set_list_items(hwnd: HWND, items: Vec<String>) {
    // SAFETY: `hwnd` is a valid `OttoCustomListView` on the UI thread.
    if let Some(st) = unsafe { list_state_mut(hwnd) } {
        st.items = items;
        if let Some(sel) = st.selected
            && sel >= st.items.len()
        {
            st.selected = st.items.len().checked_sub(1);
        }
        let mut rect = RECT::default();
        // SAFETY: Queries client rect and repaints list.
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
            st.clamp_scroll(rect.bottom - rect.top);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

pub fn set_list_selected(hwnd: HWND, sel: Option<usize>) {
    // SAFETY: `hwnd` is a valid `OttoCustomListView` on the UI thread.
    if let Some(st) = unsafe { list_state_mut(hwnd) } {
        st.selected = sel.filter(|&i| i < st.items.len());
        let mut rect = RECT::default();
        // SAFETY: Queries client rect, scrolls selection into view, and repaints.
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
            if let Some(idx) = st.selected {
                st.ensure_visible(idx, rect.bottom - rect.top);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

pub fn get_list_selected(hwnd: HWND) -> Option<usize> {
    // SAFETY: `hwnd` is a valid `OttoCustomListView` on the UI thread.
    unsafe { list_state_mut(hwnd) }.and_then(|st| st.selected)
}

/// Enables or disables drag-and-drop row reordering for this [`CustomListView`].
pub fn set_list_reorderable(hwnd: HWND, enabled: bool) {
    // SAFETY: `hwnd` is a valid `OttoCustomListView` on the UI thread.
    if let Some(st) = unsafe { list_state_mut(hwnd) } {
        st.reorderable = enabled;
        if !enabled {
            st.drag_from = None;
            st.dragging = false;
            st.drop_slot = None;
        }
    }
}

pub fn set_list_theme(
    hwnd: HWND,
    pal: ThemePalette,
    font_regular: HFONT,
    font_semibold: HFONT,
    font_small: HFONT,
) {
    // SAFETY: `hwnd` is a valid `OttoCustomListView` on the UI thread.
    if let Some(st) = unsafe { list_state_mut(hwnd) } {
        st.pal = pal;
        st.font_regular = font_regular;
        st.font_semibold = font_semibold;
        st.font_small = font_small;
        // SAFETY: Repaints list with updated theme palette.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn paint_custom_list(hwnd: HWND, st: &CustomListState) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: Pairs `BeginPaint` with `EndPaint`.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut rect = RECT::default();
    // SAFETY: Queries client dimensions.
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    let bg_rgb = match st.kind {
        ListKind::Profiles => st.pal.sidebar_bg_rgb,
        ListKind::Actions => st.pal.bg_rgb,
    };

    // SAFETY: Double-buffered paint using memory DC + bitmap, freed before `EndPaint`.
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));

        fill_solid_rect(mem_dc, rect, bg_rgb);
        SetBkMode(mem_dc, TRANSPARENT);

        let thumb = st.thumb_rect(rect);
        let right_pad = if thumb.is_some() { 14 } else { 4 };
        let rh = st.kind.row_height();

        for (idx, item) in st.items.iter().enumerate() {
            let y = (idx as i32) * rh - st.scroll_y;
            if y + rh < 0 || y > h {
                continue;
            }
            let selected = st.selected == Some(idx);
            let hovered = st.hovered == Some(idx);

            match st.kind {
                ListKind::Profiles => {
                    let row = RECT {
                        left: 4,
                        top: y + 1,
                        right: rect.right - right_pad,
                        bottom: y + rh - 1,
                    };
                    let is_dragged = st.dragging && st.drag_from == Some(idx);
                    if is_dragged {
                        draw_rounded_box(mem_dc, row, 4.0, st.pal.control_hover_rgb, None);
                    } else if selected {
                        draw_rounded_box(mem_dc, row, 4.0, st.pal.accent_subtle_rgb, None);
                    } else if hovered && !st.dragging {
                        draw_rounded_box(mem_dc, row, 4.0, st.pal.control_hover_rgb, None);
                    }
                    let mut text_w = utf16_vec(item);
                    let mut tr = RECT {
                        left: row.left + 10,
                        top: row.top,
                        right: row.right - 8,
                        bottom: row.bottom,
                    };
                    let font = if selected && !is_dragged {
                        st.font_semibold
                    } else {
                        st.font_regular
                    };
                    let old_font = SelectObject(mem_dc, HGDIOBJ(font.0));
                    SetTextColor(
                        mem_dc,
                        COLORREF(if is_dragged {
                            st.pal.disabled_fg_rgb
                        } else if selected {
                            st.pal.fg_rgb
                        } else {
                            st.pal.muted_fg_rgb
                        }),
                    );
                    let _ = DrawTextW(
                        mem_dc,
                        &mut text_w,
                        &mut tr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    let _ = SelectObject(mem_dc, old_font);
                }
                ListKind::Actions => {
                    let row = RECT {
                        left: 6,
                        top: y + 2,
                        right: rect.right - right_pad,
                        bottom: y + rh - 2,
                    };
                    if selected {
                        draw_rounded_box(mem_dc, row, 5.0, st.pal.row_selected_rgb, None);
                    } else if hovered {
                        draw_rounded_box(mem_dc, row, 5.0, st.pal.control_bg_rgb, None);
                    }

                    let parsed = parse_action_row(item);
                    let clean_title = strip_action_number(parsed.primary);
                    let category = infer_action_category(parsed.primary);

                    let dot_x = row.right as f32 - 12.0;
                    let dot_y = (row.top + row.bottom) as f32 * 0.5;
                    let dot_rgb = if parsed.enabled {
                        st.pal.success_dot_rgb
                    } else {
                        st.pal.disabled_fg_rgb
                    };
                    draw_filled_circle(mem_dc, dot_x, dot_y, 3.2, dot_rgb);

                    let meta_str = match (parsed.enabled, parsed.meta) {
                        (true, Some(m)) => m.to_string(),
                        (false, Some(m)) => format!("Off \u{00B7} {m}"),
                        (false, None) => "Off".to_string(),
                        (true, None) => String::new(),
                    };
                    let meta_w_px = if meta_str.is_empty() { 0 } else { 150 };

                    // Line 1: Clean action title
                    let mut title_w = utf16_vec(clean_title);
                    let mut title_r = RECT {
                        left: row.left + 12,
                        top: row.top + 5,
                        right: row.right - meta_w_px - 24,
                        bottom: row.top + 23,
                    };
                    let old_font = SelectObject(mem_dc, HGDIOBJ(st.font_semibold.0));
                    SetTextColor(
                        mem_dc,
                        COLORREF(if parsed.enabled {
                            st.pal.fg_rgb
                        } else {
                            st.pal.muted_fg_rgb
                        }),
                    );
                    let _ = DrawTextW(
                        mem_dc,
                        &mut title_w,
                        &mut title_r,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );

                    // Line 2: Muted category subtitle
                    let mut cat_w = utf16_vec(category);
                    let mut cat_r = RECT {
                        left: row.left + 12,
                        top: row.top + 23,
                        right: row.right - meta_w_px - 24,
                        bottom: row.bottom - 4,
                    };
                    let _ = SelectObject(mem_dc, HGDIOBJ(st.font_small.0));
                    SetTextColor(mem_dc, COLORREF(st.pal.muted_fg_rgb));
                    let _ = DrawTextW(
                        mem_dc,
                        &mut cat_w,
                        &mut cat_r,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );

                    // Right-aligned timing/trigger metadata
                    if !meta_str.is_empty() {
                        let mut mw = utf16_vec(&meta_str);
                        let mut mr = RECT {
                            left: row.right - meta_w_px - 22,
                            top: row.top,
                            right: row.right - 22,
                            bottom: row.bottom,
                        };
                        let _ = DrawTextW(
                            mem_dc,
                            &mut mw,
                            &mut mr,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                    }
                    let _ = SelectObject(mem_dc, old_font);
                }
            }
        }

        if st.dragging
            && let Some(slot) = st.drop_slot
        {
            let rh = st.kind.row_height();
            let raw_y = (slot as i32) * rh - st.scroll_y - 1;
            let line_y = raw_y.clamp(0, (h - 2).max(0));
            let line_rect = RECT {
                left: 6,
                top: line_y,
                right: (rect.right - right_pad - 2).max(8),
                bottom: line_y + 2,
            };
            draw_rounded_box(mem_dc, line_rect, 1.0, st.pal.accent_rgb, None);
        }

        if let Some(tr) = thumb {
            let thumb_rgb = if st.sb_hovered || st.sb_dragging {
                st.pal.scrollbar_hover_rgb
            } else {
                st.pal.scrollbar_thumb_rgb
            };
            draw_rounded_box(mem_dc, tr, 2.5, thumb_rgb, None);
        }

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn list_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            // SAFETY: Clamps scroll offset on resize.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let h = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                st.clamp_scroll(h);
                // SAFETY: Repaints cleanly after resize.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_PAINT => {
            // SAFETY: Reads valid `CustomListState` for this window.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                paint_custom_list(hwnd, st);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Updates hover row or scrollbar drag position.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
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
                let mut rect = RECT::default();
                // SAFETY: Reads client rect.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let ch = rect.bottom - rect.top;
                if st.sb_dragging {
                    let max_s = st.max_scroll(ch);
                    if max_s > 0 {
                        let thumb_h = ((ch - 8) as i64 * ch as i64
                            / st.content_height().max(1) as i64)
                            .max(24) as i32;
                        let track_span = (ch - 8 - thumb_h).max(1);
                        let dy = y - st.sb_drag_start_y;
                        st.scroll_y = (st.sb_drag_start_scroll
                            + ((dy as i64 * max_s as i64) / track_span as i64) as i32)
                            .clamp(0, max_s);
                        // SAFETY: Repaints dragged scroll position.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                    return LRESULT(0);
                }

                if st.drag_from.is_some() {
                    if !st.dragging && (y - st.drag_start_y).abs() >= DRAG_THRESHOLD_PX {
                        st.dragging = true;
                    }
                    if st.dragging {
                        let rh = st.kind.row_height();
                        // Gently auto-scroll near top/bottom edges while dragging an overflowing list.
                        let max_s = st.max_scroll(ch);
                        if max_s > 0 {
                            if y < 10 {
                                st.scroll_y = (st.scroll_y - rh / 3).max(0);
                            } else if y > ch - 10 {
                                st.scroll_y = (st.scroll_y + rh / 3).min(max_s);
                            }
                        }
                        let raw_slot = (y + st.scroll_y + rh / 2).max(0) / rh;
                        let new_slot = (raw_slot as usize).min(st.items.len());
                        if st.drop_slot != Some(new_slot) {
                            st.drop_slot = Some(new_slot);
                        }
                        // SAFETY: Repaints dragged row highlight and insertion indicator line.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                    return LRESULT(0);
                }

                let over_sb = st.thumb_rect(rect).is_some() && x >= rect.right - SCROLLBAR_HIT_W;
                let new_hover = if over_sb {
                    None
                } else {
                    let idx = ((y + st.scroll_y) / st.kind.row_height()) as usize;
                    if y >= 0 && idx < st.items.len() {
                        Some(idx)
                    } else {
                        None
                    }
                };
                if st.sb_hovered != over_sb || st.hovered != new_hover {
                    st.sb_hovered = over_sb;
                    st.hovered = new_hover;
                    // SAFETY: Repaints hover highlight cleanly.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: Clears hover flags on mouse leave.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                st.tracking_mouse = false;
                if st.hovered.is_some() || st.sb_hovered {
                    st.hovered = None;
                    st.sb_hovered = false;
                    // SAFETY: Repaints resting state.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            // SAFETY: Scrolls list smoothly on mouse wheel.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let mut rect = RECT::default();
                // SAFETY: Reads client height.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let step = st.kind.row_height();
                let prev = st.scroll_y;
                if delta > 0 {
                    st.scroll_y -= step;
                } else if delta < 0 {
                    st.scroll_y += step;
                }
                st.clamp_scroll(rect.bottom - rect.top);
                if st.scroll_y != prev {
                    // SAFETY: Repaints scrolled rows.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Focuses list and handles row selection or scrollbar drag start.
            let _ = unsafe { SetFocus(Some(hwnd)) };
            // SAFETY: Reads mutable state for this list window.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let mut rect = RECT::default();
                // SAFETY: Reads client rect.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                if st.thumb_rect(rect).is_some() && x >= rect.right - SCROLLBAR_HIT_W {
                    st.sb_dragging = true;
                    st.sb_drag_start_y = y;
                    st.sb_drag_start_scroll = st.scroll_y;
                    // SAFETY: Captures mouse until `WM_LBUTTONUP`.
                    let _ = unsafe { SetCapture(hwnd) };
                    return LRESULT(0);
                }
                let idx = ((y + st.scroll_y) / st.kind.row_height()) as usize;
                if y >= 0 && idx < st.items.len() {
                    if st.reorderable {
                        st.drag_from = Some(idx);
                        st.drag_start_y = y;
                        st.dragging = false;
                        st.drop_slot = None;
                        // SAFETY: Captures mouse until `WM_LBUTTONUP` or cancel.
                        let _ = unsafe { SetCapture(hwnd) };
                        return LRESULT(0);
                    }
                    st.selected = Some(idx);
                    let owner = st.owner;
                    let cid = st.control_id;
                    // SAFETY: Repaints and notifies parent of selection change.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_LIST_SELCHANGE,
                            WPARAM(cid),
                            LPARAM(idx as isize),
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: Releases scrollbar or row drag capture if active.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                if st.sb_dragging {
                    st.sb_dragging = false;
                    // SAFETY: Balances `SetCapture`.
                    let _ = unsafe { ReleaseCapture() };
                    // SAFETY: Repaints resting scrollbar.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                } else if let Some(from) = st.drag_from.take() {
                    let was_dragging = st.dragging;
                    let slot_opt = st.drop_slot.take();
                    st.dragging = false;
                    // SAFETY: Balances `SetCapture`.
                    let _ = unsafe { ReleaseCapture() };
                    if was_dragging {
                        if let Some(slot) = slot_opt {
                            let to_index = if slot > from { slot - 1 } else { slot };
                            if to_index != from && to_index < st.items.len() {
                                let owner = st.owner;
                                // SAFETY: Notifies parent to reorder profiles `(from -> to_index)`.
                                let _ = unsafe {
                                    PostMessageW(
                                        Some(owner),
                                        WM_LIST_REORDER,
                                        WPARAM(from),
                                        LPARAM(to_index as isize),
                                    )
                                };
                            }
                        }
                        // SAFETY: Repaints resting state after drag ends.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    } else if from < st.items.len() {
                        st.selected = Some(from);
                        let owner = st.owner;
                        let cid = st.control_id;
                        // SAFETY: Normal click-to-select when movement stayed below drag threshold.
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            let _ = PostMessageW(
                                Some(owner),
                                WM_LIST_SELCHANGE,
                                WPARAM(cid),
                                LPARAM(from as isize),
                            );
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Focuses list and selects the right-clicked row immediately before menu opens.
            let _ = unsafe { SetFocus(Some(hwnd)) };
            // SAFETY: Reads mutable state for this list window.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let idx = ((y + st.scroll_y) / st.kind.row_height()) as usize;
                if y >= 0 && idx < st.items.len() && st.selected != Some(idx) {
                    st.selected = Some(idx);
                    let owner = st.owner;
                    let cid = st.control_id;
                    // SAFETY: Repaints and notifies parent of selection change before `WM_LIST_RCLICK`.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_LIST_SELCHANGE,
                            WPARAM(cid),
                            LPARAM(idx as isize),
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Notifies parent to open custom context menu at current cursor position.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let idx = ((y + st.scroll_y) / st.kind.row_height()) as usize;
                let row_lparam = if y >= 0 && idx < st.items.len() {
                    idx as isize
                } else {
                    -1
                };
                let owner = st.owner;
                let cid = st.control_id;
                // SAFETY: Posts `WM_LIST_RCLICK` to parent window.
                let _ = unsafe {
                    PostMessageW(Some(owner), WM_LIST_RCLICK, WPARAM(cid), LPARAM(row_lparam))
                };
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // SAFETY: Cancels any active drag cleanly if another window steals capture.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                let had_state = st.sb_dragging || st.drag_from.is_some() || st.dragging;
                st.sb_dragging = false;
                st.drag_from = None;
                st.dragging = false;
                st.drop_slot = None;
                if had_state {
                    // SAFETY: Repaints resting state after capture loss.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            // SAFETY: Keyboard navigation and Esc drag cancellation.
            if let Some(st) = unsafe { list_state_mut(hwnd) } {
                if vk == VK_ESCAPE.0 && (st.drag_from.is_some() || st.dragging) {
                    st.drag_from = None;
                    st.dragging = false;
                    st.drop_slot = None;
                    // SAFETY: Balances `SetCapture` and repaints resting list.
                    unsafe {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if !st.items.is_empty() {
                    let cur = st.selected.unwrap_or(0);
                    let next = if vk == VK_UP.0 {
                        cur.saturating_sub(1)
                    } else if vk == VK_DOWN.0 {
                        (cur + 1).min(st.items.len() - 1)
                    } else if vk == VK_HOME.0 {
                        0
                    } else if vk == VK_END.0 {
                        st.items.len() - 1
                    } else if vk == VK_PRIOR.0 {
                        cur.saturating_sub(5)
                    } else if vk == VK_NEXT.0 {
                        (cur + 5).min(st.items.len() - 1)
                    } else {
                        return LRESULT(0);
                    };
                    if st.selected != Some(next) {
                        st.selected = Some(next);
                        let mut rect = RECT::default();
                        let owner = st.owner;
                        let cid = st.control_id;
                        // SAFETY: Scrolls selection into view, repaints, and notifies parent.
                        unsafe {
                            let _ = GetClientRect(hwnd, &mut rect);
                            st.ensure_visible(next, rect.bottom - rect.top);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            let _ = PostMessageW(
                                Some(owner),
                                WM_LIST_SELCHANGE,
                                WPARAM(cid),
                                LPARAM(next as isize),
                            );
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims owned `Box<CustomListState>` on window destruction.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut CustomListState;
            if !ptr.is_null() {
                // SAFETY: `ptr` was allocated via `Box::into_raw` in `create_custom_list`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// =============================================================================
// Custom Monospace Activity Log View (zero native white scrollbar)
// =============================================================================

const LOG_LINE_H: i32 = 18;
const LOG_PAD_Y: i32 = 6;

struct CustomLogState {
    lines: Vec<String>,
    scroll_y: i32,
    sb_hovered: bool,
    sb_dragging: bool,
    sb_drag_start_y: i32,
    sb_drag_start_scroll: i32,
    tracking_mouse: bool,
    pal: ThemePalette,
    font_mono: HFONT,
}

impl CustomLogState {
    fn content_height(&self) -> i32 {
        (self.lines.len() as i32) * LOG_LINE_H + LOG_PAD_Y * 2
    }

    fn max_scroll(&self, client_h: i32) -> i32 {
        (self.content_height() - client_h).max(0)
    }

    fn thumb_rect(&self, client: RECT) -> Option<RECT> {
        let ch = client.bottom - client.top;
        let total = self.content_height();
        if total <= ch || ch <= 16 {
            return None;
        }
        let track_h = ch - 8;
        let thumb_h = ((track_h as i64 * ch as i64) / total as i64).max(20) as i32;
        let max_s = (total - ch).max(1);
        let thumb_y =
            4 + (((track_h - thumb_h) as i64 * self.scroll_y as i64) / max_s as i64) as i32;
        Some(RECT {
            left: client.right - SCROLLBAR_W - SCROLLBAR_MARGIN,
            top: thumb_y,
            right: client.right - SCROLLBAR_MARGIN,
            bottom: thumb_y + thumb_h,
        })
    }
}

/// Creates a borderless custom-painted monospace Activity Log with a dark rounded scrollbar.
#[allow(clippy::too_many_arguments)]
pub fn create_custom_log(
    parent: HWND,
    hinstance: HINSTANCE,
    id: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pal: ThemePalette,
    font_mono: HFONT,
) -> HWND {
    let cls = wide("OttoCustomLogView");
    // SAFETY: Loads standard arrow cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(log_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        hbrBackground: HBRUSH::default(),
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    };
    // SAFETY: Registers custom log window class (harmless if already registered).
    let _ = unsafe { RegisterClassExW(&wc) };

    let empty: [u16; 1] = [0];
    // SAFETY: Creates borderless child log window owned by `parent`.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls.as_ptr()),
            PCWSTR(empty.as_ptr()),
            WS_CHILD | WS_VISIBLE,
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

    let state = Box::new(CustomLogState {
        lines: Vec::new(),
        scroll_y: 0,
        sb_hovered: false,
        sb_dragging: false,
        sb_drag_start_y: 0,
        sb_drag_start_scroll: 0,
        tracking_mouse: false,
        pal,
        font_mono,
    });
    // SAFETY: Stores owned `Box<CustomLogState>` in `GWLP_USERDATA`; reclaimed in `WM_NCDESTROY`.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
    }
    hwnd
}

unsafe fn log_state_mut<'a>(hwnd: HWND) -> Option<&'a mut CustomLogState> {
    // SAFETY: Caller guarantees `hwnd` is a valid `OttoCustomLogView`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut CustomLogState;
    // SAFETY: Pointer stays valid until `WM_NCDESTROY`.
    unsafe { ptr.as_mut() }
}

pub fn set_log_text(hwnd: HWND, text: &str) {
    // SAFETY: `hwnd` is a valid `OttoCustomLogView` on the UI thread.
    if let Some(st) = unsafe { log_state_mut(hwnd) } {
        let new_lines: Vec<String> = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty())
            .map(ToString::to_string)
            .collect();
        if st.lines == new_lines {
            return;
        }
        st.lines = new_lines;
        let mut rect = RECT::default();
        // SAFETY: Auto-scrolls to newest entry and repaints.
        unsafe {
            let _ = GetClientRect(hwnd, &mut rect);
            st.scroll_y = st.max_scroll(rect.bottom - rect.top);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

pub fn set_log_theme(hwnd: HWND, pal: ThemePalette, font_mono: HFONT) {
    // SAFETY: `hwnd` is a valid `OttoCustomLogView` on the UI thread.
    if let Some(st) = unsafe { log_state_mut(hwnd) } {
        st.pal = pal;
        st.font_mono = font_mono;
        // SAFETY: Repaints with updated theme palette.
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

fn paint_custom_log(hwnd: HWND, st: &CustomLogState) {
    let mut ps = PAINTSTRUCT::default();
    // SAFETY: Pairs `BeginPaint` with `EndPaint`.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut rect = RECT::default();
    // SAFETY: Queries client bounds.
    let _ = unsafe { GetClientRect(hwnd, &mut rect) };
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    // SAFETY: Double-buffered offscreen paint; frees bitmap and memory DC before `EndPaint`.
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, HGDIOBJ(bmp.0));

        fill_solid_rect(mem_dc, rect, st.pal.card_bg_rgb);
        SetBkMode(mem_dc, TRANSPARENT);
        let old_font = SelectObject(mem_dc, HGDIOBJ(st.font_mono.0));

        let thumb = st.thumb_rect(rect);
        let right_pad = if thumb.is_some() { 16 } else { 10 };

        for (idx, line) in st.lines.iter().enumerate() {
            let y = LOG_PAD_Y + (idx as i32) * LOG_LINE_H - st.scroll_y;
            if y + LOG_LINE_H < 0 || y > h {
                continue;
            }
            let color = if line.contains("[ERROR]") || line.contains("[FAULT]") {
                st.pal.danger_fg_rgb
            } else if line.contains("[WARN]") {
                st.pal.warn_dot_rgb
            } else {
                st.pal.muted_fg_rgb
            };
            let mut lw = utf16_vec(line);
            let mut lr = RECT {
                left: 14,
                top: y,
                right: rect.right - right_pad,
                bottom: y + LOG_LINE_H,
            };
            SetTextColor(mem_dc, COLORREF(color));
            let _ = DrawTextW(
                mem_dc,
                &mut lw,
                &mut lr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
        let _ = SelectObject(mem_dc, old_font);

        if let Some(tr) = thumb {
            let thumb_rgb = if st.sb_hovered || st.sb_dragging {
                st.pal.scrollbar_hover_rgb
            } else {
                st.pal.scrollbar_thumb_rgb
            };
            draw_rounded_box(mem_dc, tr, 2.5, thumb_rgb, None);
        }

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        let _ = SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn log_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            // SAFETY: Clamps scroll offset on resize.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                let h = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                st.scroll_y = st.scroll_y.clamp(0, st.max_scroll(h));
                // SAFETY: Repaints resized log view.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_PAINT => {
            // SAFETY: Reads valid `CustomLogState`.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                paint_custom_log(hwnd, st);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Handles scrollbar hover and dragging.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                if !st.tracking_mouse {
                    st.tracking_mouse = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: Registers one-shot `WM_MOUSELEAVE`.
                    let _ = unsafe { TrackMouseEvent(&mut tme) };
                }
                let mut rect = RECT::default();
                // SAFETY: Reads client bounds.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let ch = rect.bottom - rect.top;
                if st.sb_dragging {
                    let max_s = st.max_scroll(ch);
                    if max_s > 0 {
                        let thumb_h = ((ch - 8) as i64 * ch as i64
                            / st.content_height().max(1) as i64)
                            .max(20) as i32;
                        let track_span = (ch - 8 - thumb_h).max(1);
                        let dy = y - st.sb_drag_start_y;
                        st.scroll_y = (st.sb_drag_start_scroll
                            + ((dy as i64 * max_s as i64) / track_span as i64) as i32)
                            .clamp(0, max_s);
                        // SAFETY: Repaints dragged scroll view.
                        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    }
                    return LRESULT(0);
                }
                let over_sb = st.thumb_rect(rect).is_some() && x >= rect.right - SCROLLBAR_HIT_W;
                if st.sb_hovered != over_sb {
                    st.sb_hovered = over_sb;
                    // SAFETY: Repaints scrollbar hover highlight.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            // SAFETY: Clears scrollbar hover state.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                st.tracking_mouse = false;
                if st.sb_hovered {
                    st.sb_hovered = false;
                    // SAFETY: Repaints resting scrollbar.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            // SAFETY: Scrolls log smoothly by 3 lines per wheel notch.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                let mut rect = RECT::default();
                // SAFETY: Queries client height.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                let step = LOG_LINE_H * 3;
                let prev = st.scroll_y;
                if delta > 0 {
                    st.scroll_y = (st.scroll_y - step).max(0);
                } else if delta < 0 {
                    st.scroll_y = (st.scroll_y + step).min(st.max_scroll(rect.bottom - rect.top));
                }
                if st.scroll_y != prev {
                    // SAFETY: Repaints scrolled log lines.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: Starts scrollbar drag if clicked on thumb track.
            if let Some(st) = unsafe { log_state_mut(hwnd) } {
                let mut rect = RECT::default();
                // SAFETY: Reads client bounds.
                let _ = unsafe { GetClientRect(hwnd, &mut rect) };
                if st.thumb_rect(rect).is_some() && x >= rect.right - SCROLLBAR_HIT_W {
                    st.sb_dragging = true;
                    st.sb_drag_start_y = y;
                    st.sb_drag_start_scroll = st.scroll_y;
                    // SAFETY: Captures mouse until `WM_LBUTTONUP`.
                    let _ = unsafe { SetCapture(hwnd) };
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            // SAFETY: Releases scrollbar drag capture.
            if let Some(st) = unsafe { log_state_mut(hwnd) }
                && st.sb_dragging
            {
                st.sb_dragging = false;
                // SAFETY: Balances `SetCapture`.
                let _ = unsafe { ReleaseCapture() };
                // SAFETY: Repaints resting scrollbar.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Reclaims owned `Box<CustomLogState>`.
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut CustomLogState;
            if !ptr.is_null() {
                // SAFETY: `ptr` was allocated via `Box::into_raw` in `create_custom_log`.
                let _ = unsafe { Box::from_raw(ptr) };
            }
            LRESULT(0)
        }
        // SAFETY: Delegates unhandled messages to default Win32 procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
