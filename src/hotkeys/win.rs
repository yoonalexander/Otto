//! Win32 `RegisterHotKey` message-thread wrapper.
//!
//! Uses a dedicated thread message queue (`GetMessageW` + `PostThreadMessageW(WM_QUIT)`)
//! with `MOD_NOREPEAT` and **no** global keyboard/mouse hooks. All `unsafe` Win32 calls
//! live in this module with `// SAFETY:` comments on every block.

use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
};

use crate::input::win::translate::translate_key;

use super::backend::{
    HotkeyError, HotkeyEvent, hotkey_error_from_win32, hotkey_id, profile_hotkey_id,
    profile_index_from_id, role_from_id,
};
use super::conflict::{HotkeyBinding, HotkeyModifiers, validate_hotkey_bindings};

/// Converts Otto's side-independent modifiers to Win32 `RegisterHotKey` flags,
/// always including `MOD_NOREPEAT`.
pub fn to_win32_mods(mods: HotkeyModifiers) -> HOT_KEY_MODIFIERS {
    let mut flags = MOD_NOREPEAT;
    if mods.ctrl {
        flags |= MOD_CONTROL;
    }
    if mods.alt {
        flags |= MOD_ALT;
    }
    if mods.shift {
        flags |= MOD_SHIFT;
    }
    if mods.win {
        flags |= MOD_WIN;
    }
    flags
}

/// Internal seam wrapping `RegisterHotKey`/`UnregisterHotKey` for deterministic unit tests.
trait RawHotkeyRegistrar {
    fn register(&mut self, id: i32, mods: HOT_KEY_MODIFIERS, vk: u32) -> Result<(), u32>;
    fn unregister(&mut self, id: i32);
}

struct OsHotkeyRegistrar;

impl RawHotkeyRegistrar for OsHotkeyRegistrar {
    fn register(&mut self, id: i32, mods: HOT_KEY_MODIFIERS, vk: u32) -> Result<(), u32> {
        // SAFETY: `hwnd = None` registers the hotkey against the calling thread's message
        // queue; `id`, `mods`, and `vk` are plain value parameters.
        unsafe { RegisterHotKey(None, id, mods, vk) }.map_err(|err| err.code().0 as u32 & 0xFFFF)
    }

    fn unregister(&mut self, id: i32) {
        // SAFETY: Unregisters a hotkey ID previously registered on the calling thread.
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}

/// Registers all bindings in order. On failure, unregisters any bindings that succeeded
/// so no registrations leak.
fn register_all(
    bindings: &[HotkeyBinding],
    registrar: &mut impl RawHotkeyRegistrar,
) -> Result<Vec<i32>, HotkeyError> {
    if let Some(conflict) = validate_hotkey_bindings(bindings).into_iter().next() {
        let binding = match conflict {
            super::conflict::HotkeyConflict::DuplicateControlBindings { second, .. } => second,
            super::conflict::HotkeyConflict::ActionConflictsWithHotkey { hotkey, .. } => hotkey,
        };
        return Err(HotkeyError::DuplicateBinding { binding });
    }

    let mut registered = Vec::with_capacity(bindings.len());
    for &binding in bindings {
        let id = hotkey_id(binding.role);
        let mods = to_win32_mods(binding.modifiers);
        let vk = u32::from(translate_key(binding.key).vk.0);
        match registrar.register(id, mods, vk) {
            Ok(()) => registered.push(id),
            Err(code) => {
                for prev_id in registered.drain(..) {
                    registrar.unregister(prev_id);
                }
                return Err(hotkey_error_from_win32(binding.role, binding, code));
            }
        }
    }
    Ok(registered)
}

/// Handle to a running Win32 `RegisterHotKey` message thread.
pub struct HotkeyThreadHandle {
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

impl HotkeyThreadHandle {
    /// Spawns the hotkey thread and waits synchronously for startup registration results.
    pub fn spawn(
        bindings: Vec<HotkeyBinding>,
        event_tx: Sender<HotkeyEvent>,
    ) -> Result<Self, HotkeyError> {
        Self::spawn_with_profiles(bindings, Vec::new(), event_tx).map(|(handle, _)| handle)
    }

    /// Spawns the hotkey thread registering global control hotkeys (`Toggle`, `EmergencyStop`)
    /// plus optional profile switch hotkeys.
    ///
    /// On partial failure of a profile hotkey, global control hotkeys (`EmergencyStop`) remain
    /// registered and active; the failure message is returned in the `warnings` vector.
    pub fn spawn_with_profiles(
        bindings: Vec<HotkeyBinding>,
        profile_bindings: Vec<(usize, HotkeyBinding)>,
        event_tx: Sender<HotkeyEvent>,
    ) -> Result<(Self, Vec<String>), HotkeyError> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let join_handle = thread::Builder::new()
            .name("otto-hotkeys".to_string())
            .spawn(move || {
                // Force creation of this thread's message queue before signaling ready.
                let mut msg = MSG::default();
                // SAFETY: `msg` is a valid writable `MSG` on the stack; `PM_NOREMOVE` does not
                // remove any messages.
                let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };

                // SAFETY: `GetCurrentThreadId` has no pointer parameters or preconditions.
                let thread_id = unsafe { GetCurrentThreadId() };

                let mut registrar = OsHotkeyRegistrar;
                let mut registered = match register_all(&bindings, &mut registrar) {
                    Ok(ids) => ids,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };

                let mut warnings = Vec::new();
                for (profile_idx, binding) in profile_bindings {
                    let id = profile_hotkey_id(profile_idx);
                    let mods = to_win32_mods(binding.modifiers);
                    let vk = u32::from(translate_key(binding.key).vk.0);
                    match registrar.register(id, mods, vk) {
                        Ok(()) => registered.push(id),
                        Err(code) => {
                            let err = if code == super::backend::ERROR_HOTKEY_ALREADY_REGISTERED {
                                format!(
                                    "Profile hotkey ({binding}) is already used by another program."
                                )
                            } else {
                                format!(
                                    "Could not register profile hotkey ({binding}) (Win32 error {code})."
                                )
                            };
                            warnings.push(err);
                        }
                    }
                }

                let _ = ready_tx.send(Ok((thread_id, warnings)));

                loop {
                    // SAFETY: `msg` is a valid writable `MSG` on the stack; `hwnd = None`
                    // reads messages posted to this thread.
                    let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
                    if status <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY {
                        let id = msg.wParam.0 as i32;
                        if let Some(role) = role_from_id(id) {
                            let _ = event_tx.send(HotkeyEvent::Pressed(role));
                        } else if let Some(profile_idx) = profile_index_from_id(id) {
                            let _ = event_tx.send(HotkeyEvent::ProfilePressed(profile_idx));
                        }
                    }
                }

                for id in registered {
                    registrar.unregister(id);
                }
            })
            .map_err(|err| HotkeyError::ThreadSpawnFailed {
                detail: err.to_string(),
            })?;

        match ready_rx.recv() {
            Ok(Ok((thread_id, warnings))) => Ok((
                Self {
                    thread_id,
                    join_handle: Some(join_handle),
                },
                warnings,
            )),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(HotkeyError::ThreadSpawnFailed {
                    detail: "Hotkey thread exited before reporting registration status."
                        .to_string(),
                })
            }
        }
    }

    /// Posts `WM_QUIT` to the hotkey thread and waits for it to unregister and exit.
    pub fn shutdown(mut self) {
        // SAFETY: `self.thread_id` belongs to the spawned hotkey thread whose message queue
        // was created before `spawn` returned.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HotkeyThreadHandle {
    fn drop(&mut self) {
        if let Some(handle) = self.join_handle.take() {
            // SAFETY: Posts `WM_QUIT` to the hotkey thread so it unregisters cleanly.
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::backend::ERROR_HOTKEY_ALREADY_REGISTERED;
    use crate::hotkeys::conflict::ControlHotkeyRole;
    use crate::input::key::Key;

    struct FakeRegistrar {
        fail_id: Option<(i32, u32)>,
        registered: Vec<i32>,
        unregistered: Vec<i32>,
    }

    impl RawHotkeyRegistrar for FakeRegistrar {
        fn register(&mut self, id: i32, _mods: HOT_KEY_MODIFIERS, _vk: u32) -> Result<(), u32> {
            if let Some((fail_id, code)) = self.fail_id
                && id == fail_id
            {
                return Err(code);
            }
            self.registered.push(id);
            Ok(())
        }

        fn unregister(&mut self, id: i32) {
            self.unregistered.push(id);
        }
    }

    #[test]
    fn to_win32_mods_sets_norepeat_and_expected_flags() {
        let none = to_win32_mods(HotkeyModifiers::NONE);
        assert_eq!(none, MOD_NOREPEAT);

        let all = to_win32_mods(HotkeyModifiers {
            ctrl: true,
            alt: true,
            shift: true,
            win: true,
        });
        assert_eq!(
            all,
            MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN
        );
    }

    #[test]
    fn partial_registration_failure_unregisters_previous_bindings() {
        let bindings = HotkeyBinding::default_bindings();
        let mut fake = FakeRegistrar {
            fail_id: Some((
                hotkey_id(ControlHotkeyRole::EmergencyStop),
                ERROR_HOTKEY_ALREADY_REGISTERED,
            )),
            registered: Vec::new(),
            unregistered: Vec::new(),
        };
        let err = register_all(&bindings, &mut fake).unwrap_err();
        assert!(err.to_string().contains("already used by another program"));
        assert_eq!(fake.registered, vec![hotkey_id(ControlHotkeyRole::Toggle)]);
        assert_eq!(
            fake.unregistered,
            vec![hotkey_id(ControlHotkeyRole::Toggle)]
        );
    }

    #[test]
    fn duplicate_bindings_rejected_without_registering() {
        let bindings = vec![
            HotkeyBinding {
                role: ControlHotkeyRole::Toggle,
                key: Key::F9,
                modifiers: HotkeyModifiers::NONE,
            },
            HotkeyBinding {
                role: ControlHotkeyRole::EmergencyStop,
                key: Key::F9,
                modifiers: HotkeyModifiers::NONE,
            },
        ];
        let mut fake = FakeRegistrar {
            fail_id: None,
            registered: Vec::new(),
            unregistered: Vec::new(),
        };
        let err = register_all(&bindings, &mut fake).unwrap_err();
        assert!(matches!(err, HotkeyError::DuplicateBinding { .. }));
        assert!(fake.registered.is_empty());
    }
}
