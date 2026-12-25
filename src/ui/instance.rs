//! Single-instance guard backed by a session-local named Win32 mutex.
//!
//! All `unsafe` Win32 calls live in this module with `// SAFETY:` comments.

use std::fmt;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

/// Default mutex name scoped to the current user session (`Local\`).
pub const DEFAULT_INSTANCE_MUTEX_NAME: &str = "Local\\Otto_SingleInstance_Mutex_v1";

/// Error returned when acquiring [`SingleInstanceGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceError {
    AlreadyRunning,
    CreateFailed { detail: String },
}

impl fmt::Display for InstanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstanceError::AlreadyRunning => {
                f.write_str("Otto is already running. Check your system tray.")
            }
            InstanceError::CreateFailed { detail } => {
                write!(f, "Could not create single-instance mutex: {detail}")
            }
        }
    }
}

impl std::error::Error for InstanceError {}

/// RAII handle guarding a single running Otto instance.
///
/// The mutex handle is closed automatically on drop.
#[derive(Debug)]
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquires the default Otto single-instance mutex.
    pub fn acquire_default() -> Result<Self, InstanceError> {
        Self::acquire_named(DEFAULT_INSTANCE_MUTEX_NAME)
    }

    /// Acquires a named session-local mutex. Returns [`InstanceError::AlreadyRunning`] if
    /// another handle with the same name already exists.
    pub fn acquire_named(name: &str) -> Result<Self, InstanceError> {
        let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 string; `CreateMutexW`
        // accepts `None` security attributes and `false` initial ownership.
        let handle =
            unsafe { CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())) }.map_err(|e| {
                InstanceError::CreateFailed {
                    detail: e.to_string(),
                }
            })?;
        // SAFETY: `GetLastError` has no preconditions and is read immediately after
        // `CreateMutexW` succeeds to detect an already-existing named mutex.
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is a valid open mutex handle returned by `CreateMutexW`.
            let _ = unsafe { CloseHandle(handle) };
            return Err(InstanceError::AlreadyRunning);
        }
        Ok(Self { handle })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is uniquely owned by this guard and closed once on drop.
            let _ = unsafe { CloseHandle(self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn named_mutex_rejects_second_acquire_and_releases_on_drop() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pid = std::process::id();
        let name = format!("Local\\Otto_Test_{pid}_{nanos}");

        let first = SingleInstanceGuard::acquire_named(&name).expect("first acquire succeeds");
        assert_eq!(
            SingleInstanceGuard::acquire_named(&name).unwrap_err(),
            InstanceError::AlreadyRunning
        );

        drop(first);

        let third = SingleInstanceGuard::acquire_named(&name).expect("acquire after drop succeeds");
        drop(third);
    }
}
