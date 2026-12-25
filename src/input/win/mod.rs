//! Win32 keyboard `SendInput` backend.
//!
//! All `unsafe` Win32 calls for keyboard dispatch live in this module.
//! Translation from logical keys to Win32 virtual-key codes lives in [`translate`]
//! (`#![forbid(unsafe_code)]`).

pub mod mouse;
pub mod mouse_math;
pub mod translate;

use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput,
    VIRTUAL_KEY,
};

use crate::input::event::InputEvent;
use crate::input::sink::{DispatchError, InputSink, TextSink};

use self::translate::build_input_event;

/// Raw return count and optional last error code from a single `SendInput` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SendOutcome {
    sent: usize,
    last_error: Option<u32>,
}

/// Internal seam wrapping Win32 `SendInput` so unit tests can verify every return-count
/// case without generating real keyboard input.
trait RawSendInput {
    fn send(&mut self, inputs: &[INPUT]) -> SendOutcome;
}

struct OsSendInput;

impl RawSendInput for OsSendInput {
    fn send(&mut self, inputs: &[INPUT]) -> SendOutcome {
        if inputs.is_empty() {
            return SendOutcome {
                sent: 0,
                last_error: None,
            };
        }
        let cb_size = std::mem::size_of::<INPUT>() as i32;
        // SAFETY: `inputs` is a valid, non-empty slice of initialized `INPUT` values
        // (`INPUT_KEYBOARD`) and `cb_size` equals `std::mem::size_of::<INPUT>()`, matching
        // Win32 `SendInput`'s contract.
        let sent = unsafe { SendInput(inputs, cb_size) } as usize;
        let last_error = if sent == 0 {
            // SAFETY: `GetLastError` has no preconditions and reads the calling thread's
            // last-error code immediately after `SendInput` returned 0.
            Some(unsafe { GetLastError().0 })
        } else {
            None
        };
        SendOutcome { sent, last_error }
    }
}

/// Win32 `SendInput` implementation of [`InputSink`] for keyboard events.
///
/// Does not retry internally; maps `SendInput`'s return count directly to the
/// [`InputSink`] contract.
#[derive(Debug, Default)]
pub struct WinKeyboardSink {
    _private: (),
}

impl WinKeyboardSink {
    /// Creates a new Win32 keyboard sink.
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl InputSink for WinKeyboardSink {
    fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), DispatchError> {
        dispatch_with(events, &mut OsSendInput)
    }
}

/// Encodes `text` into Win32 `KEYEVENTF_UNICODE` key-down / key-up `INPUT` pairs using
/// UTF-16 code units (supporting ASCII, accented characters, and emoji surrogate pairs).
pub fn build_unicode_inputs(text: &str) -> Vec<INPUT> {
    let mut inputs = Vec::with_capacity(text.len().saturating_mul(2));
    for unit in text.encode_utf16() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    inputs
}

impl TextSink for WinKeyboardSink {
    fn type_text(&mut self, text: &str) -> Result<(), DispatchError> {
        if text.is_empty() {
            return Ok(());
        }
        let inputs = build_unicode_inputs(text);
        let outcome = OsSendInput.send(&inputs);
        let total = inputs.len();
        if outcome.sent == total {
            Ok(())
        } else if outcome.sent == 0 {
            let detail = match outcome.last_error {
                Some(code) => {
                    format!("SendInput accepted 0 of {total} unicode event(s) (Win32 error {code})")
                }
                None => format!("SendInput accepted 0 of {total} unicode event(s)"),
            };
            Err(DispatchError::Failed { detail })
        } else {
            Err(DispatchError::Partial {
                accepted: outcome.sent,
                detail: format!(
                    "SendInput accepted {} of {total} unicode event(s)",
                    outcome.sent
                ),
            })
        }
    }
}

fn dispatch_with(
    events: &[InputEvent],
    sender: &mut impl RawSendInput,
) -> Result<(), DispatchError> {
    if events.is_empty() {
        return Ok(());
    }

    let inputs: Vec<INPUT> = events.iter().copied().map(build_input_event).collect();
    let outcome = sender.send(&inputs);
    let total = inputs.len();

    if outcome.sent == total {
        Ok(())
    } else if outcome.sent == 0 {
        let detail = match outcome.last_error {
            Some(code) => format!("SendInput accepted 0 of {total} event(s) (Win32 error {code})"),
            None => format!("SendInput accepted 0 of {total} event(s)"),
        };
        Err(DispatchError::Failed { detail })
    } else if outcome.sent < total {
        Err(DispatchError::Partial {
            accepted: outcome.sent,
            detail: format!("SendInput accepted {} of {total} event(s)", outcome.sent),
        })
    } else {
        // Impossible under the documented Win32 contract; do not panic and report the
        // invalid count as `Partial` so `HeldInputs` fails closed.
        Err(DispatchError::Partial {
            accepted: outcome.sent,
            detail: format!(
                "SendInput reported invalid count {} for a batch of {total} event(s)",
                outcome.sent
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::event::KeyboardInput;
    use crate::input::key::Key;

    struct ScriptedSender {
        outcome: SendOutcome,
        calls: usize,
        last_len: usize,
    }

    impl ScriptedSender {
        fn new(outcome: SendOutcome) -> Self {
            Self {
                outcome,
                calls: 0,
                last_len: 0,
            }
        }
    }

    impl RawSendInput for ScriptedSender {
        fn send(&mut self, inputs: &[INPUT]) -> SendOutcome {
            self.calls += 1;
            self.last_len = inputs.len();
            self.outcome
        }
    }

    fn sample_batch() -> Vec<InputEvent> {
        vec![
            InputEvent::KeyDown(KeyboardInput::Key(Key::A)),
            InputEvent::KeyUp(KeyboardInput::Key(Key::A)),
            InputEvent::KeyDown(KeyboardInput::Key(Key::B)),
        ]
    }

    #[test]
    fn empty_batch_succeeds_without_calling_send_input() {
        let mut sender = ScriptedSender::new(SendOutcome {
            sent: 0,
            last_error: Some(5),
        });
        assert_eq!(dispatch_with(&[], &mut sender), Ok(()));
        assert_eq!(sender.calls, 0);
    }

    #[test]
    fn full_acceptance_returns_ok_without_retry() {
        let batch = sample_batch();
        let mut sender = ScriptedSender::new(SendOutcome {
            sent: batch.len(),
            last_error: None,
        });
        assert_eq!(dispatch_with(&batch, &mut sender), Ok(()));
        assert_eq!(sender.calls, 1);
        assert_eq!(sender.last_len, batch.len());
    }

    #[test]
    fn zero_acceptance_returns_failed_with_error_code_and_no_retry() {
        let batch = sample_batch();
        let mut sender = ScriptedSender::new(SendOutcome {
            sent: 0,
            last_error: Some(5),
        });
        let err = dispatch_with(&batch, &mut sender).unwrap_err();
        assert!(matches!(err, DispatchError::Failed { .. }));
        assert_eq!(err.claimed_accepted(), 0);
        assert!(err.to_string().contains("Win32 error 5"));
        assert_eq!(sender.calls, 1);
    }

    #[test]
    fn partial_acceptance_returns_partial_count_and_no_retry() {
        let batch = sample_batch();
        let mut sender = ScriptedSender::new(SendOutcome {
            sent: 2,
            last_error: None,
        });
        let err = dispatch_with(&batch, &mut sender).unwrap_err();
        assert!(matches!(err, DispatchError::Partial { accepted: 2, .. }));
        assert_eq!(err.claimed_accepted(), 2);
        assert_eq!(sender.calls, 1);
    }

    #[test]
    fn invalid_count_greater_than_len_fails_closed_without_panic() {
        let batch = sample_batch();
        let mut sender = ScriptedSender::new(SendOutcome {
            sent: batch.len() + 5,
            last_error: None,
        });
        let err = dispatch_with(&batch, &mut sender).unwrap_err();
        assert!(matches!(err, DispatchError::Partial { accepted, .. } if accepted > batch.len()));
        assert_eq!(sender.calls, 1);
    }

    #[test]
    fn build_input_event_sets_type_vk_and_flags() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT_KEYBOARD, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_UP,
        };

        let down = build_input_event(InputEvent::KeyDown(KeyboardInput::Key(Key::ArrowUp)));
        assert_eq!(down.r#type, INPUT_KEYBOARD);
        // SAFETY: `down.r#type` was just verified to be `INPUT_KEYBOARD`, so reading `ki`
        // from the `INPUT_0` union is valid.
        let ki = unsafe { down.Anonymous.ki };
        assert_eq!(ki.wVk, VK_UP);
        assert_eq!(ki.wScan, 0);
        assert_eq!(ki.dwFlags, KEYEVENTF_EXTENDEDKEY);
        assert_eq!(ki.time, 0);
        assert_eq!(ki.dwExtraInfo, 0);

        let up = build_input_event(InputEvent::KeyUp(KeyboardInput::Key(Key::ArrowUp)));
        assert_eq!(up.r#type, INPUT_KEYBOARD);
        // SAFETY: `up.r#type` was just verified to be `INPUT_KEYBOARD`, so reading `ki`
        // from the `INPUT_0` union is valid.
        let ki = unsafe { up.Anonymous.ki };
        assert_eq!(ki.dwFlags, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);
    }

    #[test]
    fn build_unicode_inputs_encodes_ascii_and_emoji_surrogate_pairs() {
        let text = "hi 🎉";
        let units: Vec<u16> = text.encode_utf16().collect();
        // 'h', 'i', ' ', plus 2 UTF-16 surrogates for 🎉 = 5 code units => 10 INPUT events.
        assert_eq!(units.len(), 5);
        let inputs = build_unicode_inputs(text);
        assert_eq!(inputs.len(), 10);

        for (i, &unit) in units.iter().enumerate() {
            let down = inputs[i * 2];
            let up = inputs[i * 2 + 1];
            assert_eq!(down.r#type, INPUT_KEYBOARD);
            assert_eq!(up.r#type, INPUT_KEYBOARD);
            // SAFETY: `r#type` was verified to be `INPUT_KEYBOARD` above.
            let kd = unsafe { down.Anonymous.ki };
            // SAFETY: `r#type` was verified to be `INPUT_KEYBOARD` above.
            let ku = unsafe { up.Anonymous.ki };
            assert_eq!(kd.wVk, VIRTUAL_KEY(0));
            assert_eq!(kd.wScan, unit);
            assert_eq!(kd.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(ku.wVk, VIRTUAL_KEY(0));
            assert_eq!(ku.wScan, unit);
            assert_eq!(ku.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
        }
    }
}
