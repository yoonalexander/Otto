//! Win32 mouse `SendInput` backend.
//!
//! All `unsafe` Win32 calls for mouse dispatch and cursor/desktop queries live in this
//! module. Pure coordinate normalization lives in [`super::mouse_math`].

use windows::Win32::Foundation::{GetLastError, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, XBUTTON1, XBUTTON2,
};

use crate::input::mouse::{MouseButton, MouseEvent, MouseSink};
use crate::input::sink::DispatchError;

use super::mouse_math::{
    BoundsError, VirtualDesktopBounds, normalize_virtual_desktop, validate_point_in_bounds,
};

/// Raw return count and optional last error code from a single `SendInput` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MouseSendOutcome {
    sent: usize,
    last_error: Option<u32>,
}

/// Internal seam wrapping Win32 `SendInput` so unit tests verify every return-count case
/// without generating real mouse input.
trait RawMouseSendInput {
    fn send(&mut self, inputs: &[INPUT]) -> MouseSendOutcome;
}

struct OsMouseSendInput;

impl RawMouseSendInput for OsMouseSendInput {
    fn send(&mut self, inputs: &[INPUT]) -> MouseSendOutcome {
        if inputs.is_empty() {
            return MouseSendOutcome {
                sent: 0,
                last_error: None,
            };
        }
        let cb_size = std::mem::size_of::<INPUT>() as i32;
        // SAFETY: `inputs` is a valid, non-empty slice of initialized `INPUT` values
        // (`INPUT_MOUSE`) and `cb_size` equals `std::mem::size_of::<INPUT>()`, matching
        // Win32 `SendInput`'s contract.
        let sent = unsafe { SendInput(inputs, cb_size) } as usize;
        let last_error = if sent == 0 {
            // SAFETY: `GetLastError` has no preconditions and reads the calling thread's
            // last-error code immediately after `SendInput` returned 0.
            Some(unsafe { GetLastError().0 })
        } else {
            None
        };
        MouseSendOutcome { sent, last_error }
    }
}

/// Queries the current Windows virtual-desktop bounds in physical pixels.
pub fn query_virtual_desktop_bounds() -> Result<VirtualDesktopBounds, BoundsError> {
    // SAFETY: `GetSystemMetrics` has no pointer parameters or preconditions.
    let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    // SAFETY: `GetSystemMetrics` has no pointer parameters or preconditions.
    let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    // SAFETY: `GetSystemMetrics` has no pointer parameters or preconditions.
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    // SAFETY: `GetSystemMetrics` has no pointer parameters or preconditions.
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    if width <= 0 || height <= 0 {
        return Err(BoundsError::InvalidDimensions { width, height });
    }
    Ok(VirtualDesktopBounds {
        left,
        top,
        width,
        height,
    })
}

/// Queries the current cursor position in virtual-desktop pixels.
pub fn query_cursor_pos() -> Result<(i32, i32), u32> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid, properly aligned writable `POINT` on the stack.
    match unsafe { GetCursorPos(&mut pt) } {
        Ok(()) => Ok((pt.x, pt.y)),
        Err(err) => Err(err.code().0 as u32),
    }
}

/// Builds a Win32 mouse `INPUT` structure for a single [`MouseEvent`].
///
/// For [`MouseEvent::MoveRelative`], converts `(cur_x + dx, cur_y + dy)` into exact
/// virtual-desktop absolute coordinates so Windows mouse acceleration cannot distort the
/// offset.
pub fn build_mouse_input_with_cursor(
    event: MouseEvent,
    bounds: VirtualDesktopBounds,
    current_pos: Option<(i32, i32)>,
) -> Result<INPUT, BoundsError> {
    let (dx, dy, mouse_data, dw_flags) = match event {
        MouseEvent::ButtonDown(MouseButton::Left) => (0, 0, 0, MOUSEEVENTF_LEFTDOWN),
        MouseEvent::ButtonUp(MouseButton::Left) => (0, 0, 0, MOUSEEVENTF_LEFTUP),
        MouseEvent::ButtonDown(MouseButton::Right) => (0, 0, 0, MOUSEEVENTF_RIGHTDOWN),
        MouseEvent::ButtonUp(MouseButton::Right) => (0, 0, 0, MOUSEEVENTF_RIGHTUP),
        MouseEvent::ButtonDown(MouseButton::Middle) => (0, 0, 0, MOUSEEVENTF_MIDDLEDOWN),
        MouseEvent::ButtonUp(MouseButton::Middle) => (0, 0, 0, MOUSEEVENTF_MIDDLEUP),
        MouseEvent::ButtonDown(MouseButton::X1) => (0, 0, u32::from(XBUTTON1), MOUSEEVENTF_XDOWN),
        MouseEvent::ButtonUp(MouseButton::X1) => (0, 0, u32::from(XBUTTON1), MOUSEEVENTF_XUP),
        MouseEvent::ButtonDown(MouseButton::X2) => (0, 0, u32::from(XBUTTON2), MOUSEEVENTF_XDOWN),
        MouseEvent::ButtonUp(MouseButton::X2) => (0, 0, u32::from(XBUTTON2), MOUSEEVENTF_XUP),
        MouseEvent::MoveTo { x, y } => {
            validate_point_in_bounds(x, y, bounds)?;
            let norm = normalize_virtual_desktop(x, y, bounds)?;
            (
                norm.dx,
                norm.dy,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            )
        }
        MouseEvent::MoveRelative { dx, dy } => {
            let (cur_x, cur_y) = current_pos.unwrap_or((0, 0));
            let target_x = cur_x.saturating_add(dx);
            let target_y = cur_y.saturating_add(dy);
            let norm = normalize_virtual_desktop(target_x, target_y, bounds)?;
            (
                norm.dx,
                norm.dy,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            )
        }
        MouseEvent::ScrollVertical { delta } => (0, 0, delta as u32, MOUSEEVENTF_WHEEL),
        MouseEvent::ScrollHorizontal { delta } => (0, 0, delta as u32, MOUSEEVENTF_HWHEEL),
    };

    Ok(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: dw_flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    })
}

/// Builds a Win32 mouse `INPUT` structure for a single [`MouseEvent`].
pub fn build_mouse_input(
    event: MouseEvent,
    bounds: VirtualDesktopBounds,
) -> Result<INPUT, BoundsError> {
    build_mouse_input_with_cursor(event, bounds, None)
}

/// Win32 `SendInput` implementation of [`MouseSink`].
///
/// Queries virtual-desktop bounds only when a batch contains [`MouseEvent::MoveTo`], so
/// current-position clicks never depend on screen metrics. Does not retry internally.
#[derive(Debug, Default)]
pub struct WinMouseSink {
    _private: (),
}

impl WinMouseSink {
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl MouseSink for WinMouseSink {
    fn dispatch(&mut self, events: &[MouseEvent]) -> Result<(), DispatchError> {
        if events.is_empty() {
            return Ok(());
        }
        let needs_bounds = events.iter().any(|e| {
            matches!(
                e,
                MouseEvent::MoveTo { .. } | MouseEvent::MoveRelative { .. }
            )
        });
        let needs_cursor = events
            .iter()
            .any(|e| matches!(e, MouseEvent::MoveRelative { .. }));

        let bounds = if needs_bounds {
            query_virtual_desktop_bounds().map_err(|err| DispatchError::Failed {
                detail: err.to_string(),
            })?
        } else {
            // Unused for button-only batches.
            VirtualDesktopBounds {
                left: 0,
                top: 0,
                width: 1,
                height: 1,
            }
        };
        let current_pos = if needs_cursor {
            Some(query_cursor_pos().map_err(|code| DispatchError::Failed {
                detail: format!("GetCursorPos failed for relative move (Win32 error {code})"),
            })?)
        } else {
            None
        };
        dispatch_mouse_with(events, bounds, current_pos, &mut OsMouseSendInput)
    }

    fn cursor_pos(&self) -> Option<(i32, i32)> {
        query_cursor_pos().ok()
    }
}

fn dispatch_mouse_with(
    events: &[MouseEvent],
    bounds: VirtualDesktopBounds,
    current_pos: Option<(i32, i32)>,
    sender: &mut impl RawMouseSendInput,
) -> Result<(), DispatchError> {
    if events.is_empty() {
        return Ok(());
    }

    let mut inputs = Vec::with_capacity(events.len());
    for &event in events {
        let input = build_mouse_input_with_cursor(event, bounds, current_pos).map_err(|err| {
            DispatchError::Failed {
                detail: err.to_string(),
            }
        })?;
        inputs.push(input);
    }

    let outcome = sender.send(&inputs);
    let total = inputs.len();

    if outcome.sent == total {
        Ok(())
    } else if outcome.sent == 0 {
        let detail = match outcome.last_error {
            Some(code) => {
                format!("SendInput accepted 0 of {total} mouse event(s) (Win32 error {code})")
            }
            None => format!("SendInput accepted 0 of {total} mouse event(s)"),
        };
        Err(DispatchError::Failed { detail })
    } else if outcome.sent < total {
        Err(DispatchError::Partial {
            accepted: outcome.sent,
            detail: format!(
                "SendInput accepted {} of {total} mouse event(s)",
                outcome.sent
            ),
        })
    } else {
        // Impossible under the documented Win32 contract; fail closed without panicking.
        Err(DispatchError::Partial {
            accepted: outcome.sent,
            detail: format!(
                "SendInput reported invalid count {} for a batch of {total} mouse event(s)",
                outcome.sent
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScriptedMouseSender {
        outcome: MouseSendOutcome,
        calls: usize,
        last_len: usize,
    }

    impl ScriptedMouseSender {
        fn new(outcome: MouseSendOutcome) -> Self {
            Self {
                outcome,
                calls: 0,
                last_len: 0,
            }
        }
    }

    impl RawMouseSendInput for ScriptedMouseSender {
        fn send(&mut self, inputs: &[INPUT]) -> MouseSendOutcome {
            self.calls += 1;
            self.last_len = inputs.len();
            self.outcome
        }
    }

    fn bounds() -> VirtualDesktopBounds {
        VirtualDesktopBounds {
            left: -1920,
            top: 0,
            width: 3840,
            height: 1080,
        }
    }

    fn sample_batch() -> Vec<MouseEvent> {
        vec![
            MouseEvent::MoveTo { x: -1920, y: 0 },
            MouseEvent::ButtonDown(MouseButton::Left),
            MouseEvent::ButtonUp(MouseButton::Left),
        ]
    }

    #[test]
    fn build_mouse_input_sets_type_flags_and_normalized_coords() {
        let mv = build_mouse_input(MouseEvent::MoveTo { x: 1919, y: 1079 }, bounds()).unwrap();
        assert_eq!(mv.r#type, INPUT_MOUSE);
        // SAFETY: `mv.r#type` was just verified to be `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { mv.Anonymous.mi };
        assert_eq!(mi.dx, 65_535);
        assert_eq!(mi.dy, 65_535);
        assert_eq!(
            mi.dwFlags,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK
        );

        let down = build_mouse_input(MouseEvent::ButtonDown(MouseButton::Right), bounds()).unwrap();
        assert_eq!(down.r#type, INPUT_MOUSE);
        // SAFETY: `down.r#type` was just verified to be `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { down.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_RIGHTDOWN);
        assert_eq!(mi.dx, 0);
        assert_eq!(mi.dy, 0);

        let up = build_mouse_input(MouseEvent::ButtonUp(MouseButton::Middle), bounds()).unwrap();
        // SAFETY: `up.r#type` was just verified to be `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { up.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_MIDDLEUP);

        let x1_down = build_mouse_input(MouseEvent::ButtonDown(MouseButton::X1), bounds()).unwrap();
        // SAFETY: `x1_down.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { x1_down.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_XDOWN);
        assert_eq!(mi.mouseData, 1);

        let x1_up = build_mouse_input(MouseEvent::ButtonUp(MouseButton::X1), bounds()).unwrap();
        // SAFETY: `x1_up.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { x1_up.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_XUP);
        assert_eq!(mi.mouseData, 1);

        let x2_down = build_mouse_input(MouseEvent::ButtonDown(MouseButton::X2), bounds()).unwrap();
        // SAFETY: `x2_down.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { x2_down.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_XDOWN);
        assert_eq!(mi.mouseData, 2);

        let x2_up = build_mouse_input(MouseEvent::ButtonUp(MouseButton::X2), bounds()).unwrap();
        // SAFETY: `x2_up.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { x2_up.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_XUP);
        assert_eq!(mi.mouseData, 2);

        let vscroll =
            build_mouse_input(MouseEvent::ScrollVertical { delta: -120 }, bounds()).unwrap();
        // SAFETY: `vscroll.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { vscroll.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_WHEEL);
        assert_eq!(mi.mouseData as i32, -120);

        let hscroll =
            build_mouse_input(MouseEvent::ScrollHorizontal { delta: 240 }, bounds()).unwrap();
        // SAFETY: `hscroll.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { hscroll.Anonymous.mi };
        assert_eq!(mi.dwFlags, MOUSEEVENTF_HWHEEL);
        assert_eq!(mi.mouseData as i32, 240);
    }

    #[test]
    fn move_relative_normalizes_cursor_plus_delta() {
        let b = VirtualDesktopBounds {
            left: 0,
            top: 0,
            width: 1001,
            height: 1001,
        };
        let input = build_mouse_input_with_cursor(
            MouseEvent::MoveRelative { dx: 100, dy: -50 },
            b,
            Some((400, 550)),
        )
        .unwrap();
        let expected = normalize_virtual_desktop(500, 500, b).unwrap();
        // SAFETY: `input.r#type` is `INPUT_MOUSE`, so reading `mi` is valid.
        let mi = unsafe { input.Anonymous.mi };
        assert_eq!(mi.dx, expected.dx);
        assert_eq!(mi.dy, expected.dy);
        assert_eq!(
            mi.dwFlags,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK
        );
    }

    #[test]
    fn dispatch_mouse_with_rejects_out_of_bounds_move_to() {
        let mut sender = ScriptedMouseSender::new(MouseSendOutcome {
            sent: 1,
            last_error: None,
        });
        let err = dispatch_mouse_with(
            &[MouseEvent::MoveTo { x: 5000, y: 500 }],
            bounds(),
            None,
            &mut sender,
        )
        .unwrap_err();
        assert!(matches!(err, DispatchError::Failed { .. }));
        assert!(err.to_string().contains("outside virtual desktop bounds"));
        assert_eq!(sender.calls, 0);
    }

    #[test]
    fn empty_batch_succeeds_without_calling_send_input() {
        let mut sender = ScriptedMouseSender::new(MouseSendOutcome {
            sent: 0,
            last_error: Some(5),
        });
        assert_eq!(
            dispatch_mouse_with(&[], bounds(), None, &mut sender),
            Ok(())
        );
        assert_eq!(sender.calls, 0);
    }

    #[test]
    fn full_zero_partial_and_invalid_return_counts() {
        let batch = sample_batch();

        let mut full = ScriptedMouseSender::new(MouseSendOutcome {
            sent: batch.len(),
            last_error: None,
        });
        assert_eq!(
            dispatch_mouse_with(&batch, bounds(), None, &mut full),
            Ok(())
        );
        assert_eq!(full.calls, 1);
        assert_eq!(full.last_len, batch.len());

        let mut zero = ScriptedMouseSender::new(MouseSendOutcome {
            sent: 0,
            last_error: Some(5),
        });
        let err = dispatch_mouse_with(&batch, bounds(), None, &mut zero).unwrap_err();
        assert!(matches!(err, DispatchError::Failed { .. }));
        assert!(err.to_string().contains("Win32 error 5"));
        assert_eq!(zero.calls, 1);

        let mut partial = ScriptedMouseSender::new(MouseSendOutcome {
            sent: 1,
            last_error: None,
        });
        let err = dispatch_mouse_with(&batch, bounds(), None, &mut partial).unwrap_err();
        assert!(matches!(err, DispatchError::Partial { accepted: 1, .. }));
        assert_eq!(partial.calls, 1);

        let mut invalid = ScriptedMouseSender::new(MouseSendOutcome {
            sent: batch.len() + 3,
            last_error: None,
        });
        let err = dispatch_mouse_with(&batch, bounds(), None, &mut invalid).unwrap_err();
        assert!(matches!(err, DispatchError::Partial { accepted, .. } if accepted > batch.len()));
        assert_eq!(invalid.calls, 1);
    }
}
