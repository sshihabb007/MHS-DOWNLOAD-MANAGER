use std::ptr;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{Win32Error, Win32Result};

/// RAII guard for Win32 `LocalAlloc` output buffers returned by DPAPI (`CRYPT_INTEGER_BLOB`).
///
/// Guarantees that every byte in `ptr[..len]` is zeroized **strictly before** calling the
/// deallocator (`LocalFree`), even during stack unwinding on panic (`SEC-03`).
struct ZeroizingLocalBlob<F: FnMut(*mut u8)> {
    ptr: *mut u8,
    len: usize,
    free_fn: F,
}

impl<F: FnMut(*mut u8)> ZeroizingLocalBlob<F> {
    fn new(ptr: *mut u8, len: usize, free_fn: F) -> Self {
        Self { ptr, len, free_fn }
    }

    fn as_slice(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            &[]
        } else {
            // SAFETY: `CryptProtectData`/`CryptUnprotectData` allocated `self.len` readable bytes
            // at `self.ptr` and keeps them valid until `LocalFree` in `Drop`.
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }
}

impl<F: FnMut(*mut u8)> Drop for ZeroizingLocalBlob<F> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            if self.len > 0 {
                // SAFETY: `self.ptr` points to `self.len` writable `LocalAlloc` bytes.
                let buf = unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) };
                buf.zeroize();
            }
            (self.free_fn)(self.ptr);
            self.ptr = ptr::null_mut();
            self.len = 0;
        }
    }
}

fn free_local_alloc(ptr: *mut u8) {
    if !ptr.is_null() {
        // SAFETY: `ptr` was returned by `CryptProtectData` / `CryptUnprotectData` via `LocalAlloc`.
        unsafe {
            LocalFree(ptr.cast());
        }
    }
}

static EMPTY_NON_NULL: [u8; 1] = [0];

fn make_input_blob(bytes: &[u8], op: &'static str) -> Win32Result<CRYPT_INTEGER_BLOB> {
    let cb = u32::try_from(bytes.len())
        .map_err(|_| Win32Error::Dpapi(format!("{op}: input exceeds u32::MAX bytes")))?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: cb,
        pbData: if bytes.is_empty() {
            EMPTY_NON_NULL.as_ptr() as *mut u8
        } else {
            bytes.as_ptr() as *mut u8
        },
    })
}

/// Protects `plaintext` with Win32 DPAPI (`CurrentUser` scope, `CRYPTPROTECT_UI_FORBIDDEN`)
/// using the exact raw `entropy` byte slice (with no NUL terminator added).
pub fn dpapi_protect(plaintext: &[u8], entropy: &[u8]) -> Win32Result<Vec<u8>> {
    let in_blob = make_input_blob(plaintext, "CryptProtectData")?;
    let entropy_blob = make_input_blob(entropy, "CryptProtectData(entropy)")?;
    let entropy_ptr = if entropy.is_empty() {
        ptr::null()
    } else {
        &entropy_blob as *const CRYPT_INTEGER_BLOB
    };

    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY: Input blobs reference immutable Rust slices valid for the duration of the syscall,
    // and `out_blob` receives a `LocalAlloc`-allocated ciphertext buffer freed by `ZeroizingLocalBlob`.
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            ptr::null(),
            entropy_ptr,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err(Win32Error::from_last_error("CryptProtectData"));
    }

    let guard =
        ZeroizingLocalBlob::new(out_blob.pbData, out_blob.cbData as usize, free_local_alloc);
    Ok(guard.as_slice().to_vec())
}

/// Unprotects `ciphertext` with Win32 DPAPI (`CurrentUser` scope, `CRYPTPROTECT_UI_FORBIDDEN`)
/// using the exact raw `entropy` byte slice.
///
/// The intermediate `LocalAlloc` plaintext buffer is zeroized before `LocalFree` via an RAII
/// `Drop` guard (including on panic unwind), and the returned `Vec<u8>` is wrapped in `Zeroizing`.
pub fn dpapi_unprotect(ciphertext: &[u8], entropy: &[u8]) -> Win32Result<Zeroizing<Vec<u8>>> {
    if ciphertext.is_empty() {
        return Err(Win32Error::Dpapi("empty DPAPI ciphertext".to_string()));
    }
    let in_blob = make_input_blob(ciphertext, "CryptUnprotectData")?;
    let entropy_blob = make_input_blob(entropy, "CryptUnprotectData(entropy)")?;
    let entropy_ptr = if entropy.is_empty() {
        ptr::null()
    } else {
        &entropy_blob as *const CRYPT_INTEGER_BLOB
    };

    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY: `in_blob` and `entropy_ptr` reference valid immutable slices; `out_blob` receives a
    // `LocalAlloc` plaintext buffer immediately wrapped in `ZeroizingLocalBlob`.
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            entropy_ptr,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err(Win32Error::from_last_error("CryptUnprotectData"));
    }

    let guard =
        ZeroizingLocalBlob::new(out_blob.pbData, out_blob.cbData as usize, free_local_alloc);
    let src = guard.as_slice();
    // Single exact allocation prevents Vec growth reallocations from stranding unzeroized copies.
    let mut out = Zeroizing::new(vec![0u8; src.len()]);
    out.copy_from_slice(src);
    drop(guard);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::ZeroizingLocalBlob;
    use std::cell::Cell;

    #[test]
    fn blob_guard_zeroizes_strictly_before_free_even_on_panic() {
        let mut backing = vec![0xA5u8; 64];
        let ptr = backing.as_mut_ptr();
        let len = backing.len();
        let saw_all_zero_before_free = Cell::new(false);
        let free_called = Cell::new(false);

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ZeroizingLocalBlob::new(ptr, len, |p| {
                // SAFETY: `backing` is still alive during `catch_unwind` and `p == ptr`.
                let observed = unsafe { std::slice::from_raw_parts(p, len) };
                saw_all_zero_before_free.set(observed.iter().all(|&b| b == 0));
                free_called.set(true);
            });
            panic!("simulated panic before normal return");
        }));

        assert!(res.is_err());
        assert!(free_called.get(), "free callback must run during unwind");
        assert!(
            saw_all_zero_before_free.get(),
            "pbData bytes MUST be zeroized BEFORE LocalFree callback runs"
        );
        assert!(backing.iter().all(|&b| b == 0));
    }
}
