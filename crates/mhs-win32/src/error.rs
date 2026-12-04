use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use thiserror::Error;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};

/// Tagged error algebra for Layer 0 Win32 operations.
#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("{op} failed (Win32 error {code}): {message}")]
    Win32 {
        op: &'static str,
        code: u32,
        message: String,
    },

    #[error("{op} failed (HRESULT 0x{code:08X}): {message}")]
    HResult {
        op: &'static str,
        code: i32,
        message: String,
    },

    #[error("{op} failed: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("unsafe NTFS reparse point or junction detected in path: {0}")]
    ReparsePointDetected(String),

    #[error("unsafe or invalid Windows path: {0}")]
    PathUnsafe(String),

    #[error(
        "file size ({required_bytes} bytes) exceeds 4 GiB-1 limit on {filesystem} volume {root}"
    )]
    Fat32FileTooLarge {
        filesystem: String,
        root: String,
        required_bytes: u64,
    },

    #[error(
        "insufficient disk space on {root}: {available_bytes} bytes available, {required_with_margin_bytes} bytes required (including 128 MiB margin)"
    )]
    InsufficientDiskSpace {
        root: String,
        available_bytes: u64,
        required_with_margin_bytes: u64,
    },

    #[error("DPAPI error: {0}")]
    Dpapi(String),

    #[error("invalid Win32 handle for {0}")]
    InvalidHandle(&'static str),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

/// Convenience result alias for `mhs-win32`.
pub type Win32Result<T> = Result<T, Win32Error>;

impl From<std::io::Error> for Win32Error {
    fn from(source: std::io::Error) -> Self {
        Self::Io { op: "io", source }
    }
}

impl Win32Error {
    /// Captures `GetLastError()` and constructs [`Win32Error::Win32`].
    pub fn from_last_error(op: &'static str) -> Self {
        // SAFETY: `GetLastError` reads the calling thread's last-error slot.
        let code = unsafe { GetLastError() };
        Self::from_win32_code(op, code)
    }

    /// Constructs [`Win32Error::Win32`] from an explicit Win32 error code.
    pub fn from_win32_code(op: &'static str, code: u32) -> Self {
        let message = std::io::Error::from_raw_os_error(code as i32).to_string();
        Self::Win32 { op, code, message }
    }

    /// Constructs [`Win32Error::HResult`] from a failed `HRESULT`.
    pub fn from_hresult(op: &'static str, code: i32) -> Self {
        let message = std::io::Error::from_raw_os_error(code).to_string();
        Self::HResult { op, code, message }
    }
}

/// RAII wrapper for a Win32 `HANDLE` that closes it on drop.
#[derive(Debug)]
pub(crate) struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel handles (`HANDLE`) returned for files, mutexes, job objects,
// events, processes, and power requests are process-wide kernel object handles safe to
// transfer across OS threads and close from any thread.
unsafe impl Send for OwnedHandle {}
// SAFETY: Shared references only expose the raw kernel handle value for thread-safe
// Win32 APIs (WaitForSingleObject, positioned OVERLAPPED I/O, etc.).
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    /// Wraps a `HANDLE` expected to be neither NULL nor `INVALID_HANDLE_VALUE`.
    pub(crate) fn new(op: &'static str, handle: HANDLE) -> Win32Result<Self> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(Win32Error::from_last_error(op));
        }
        Ok(Self(handle))
    }

    /// Wraps an already-validated non-null `HANDLE` (returning `None` if null or invalid).
    pub(crate) fn from_non_null(handle: HANDLE) -> Option<Self> {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(handle))
        }
    }

    #[inline]
    pub(crate) fn as_raw(&self) -> HANDLE {
        self.0
    }

    /// Transfers ownership of the raw handle out without calling `CloseHandle`.
    #[cfg(feature = "full")]
    pub(crate) fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned valid kernel handle not yet closed.
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Converts a filesystem [`Path`] to NUL-terminated UTF-16, rejecting empty paths and interior NULs.
pub(crate) fn path_to_wide_null(path: &Path) -> Win32Result<Vec<u16>> {
    if path.as_os_str().is_empty() {
        return Err(Win32Error::PathUnsafe("empty path".to_string()));
    }
    let mut wide = Vec::with_capacity(path.as_os_str().len() + 1);
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 {
            return Err(Win32Error::PathUnsafe(
                "interior NUL code unit in path".to_string(),
            ));
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

/// Converts a `&str` to NUL-terminated UTF-16, rejecting interior NULs.
pub(crate) fn str_to_wide_null(s: &str) -> Win32Result<Vec<u16>> {
    let mut wide = Vec::with_capacity(s.len() + 1);
    for unit in s.encode_utf16() {
        if unit == 0 {
            return Err(Win32Error::InvalidArgument(
                "interior NUL character in string".to_string(),
            ));
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

/// Decodes a UTF-16 slice up to the first NUL terminator (if present).
pub(crate) fn wide_slice_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Strips `\\?\` from a UTF-8 path string while preserving `\\?\UNC\...`.
pub(crate) fn strip_non_unc_verbatim_str(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let is_unc = rest
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(r"unc\"));
        if !is_unc {
            return rest;
        }
    }
    raw
}
