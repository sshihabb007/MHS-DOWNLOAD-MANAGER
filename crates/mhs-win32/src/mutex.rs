use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP,
    TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, CreateWellKnownSid, InitializeSecurityDescriptor, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, SetSecurityDescriptorDacl,
    WinAuthenticatedUserSid, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, MUTEX_ALL_ACCESS, OpenMutexW, ReleaseMutex,
};

use crate::error::{OwnedHandle, Win32Error, Win32Result, str_to_wide_null};

/// Named Win32 mutex held by `Setup.exe` while installing or updating.
pub const INSTALLER_ACTIVE_MUTEX_NAME: &str = r"Local\ShihabMehediIDM_InstallerActive";

const READ_CONTROL_RIGHT: u32 = 0x0002_0000;

/// Returns the per-port single-instance Win32 mutex name (`Local\ShihabMehediIDM_Instance_<port>`).
pub fn instance_mutex_name(port: u16) -> String {
    format!(r"Local\ShihabMehediIDM_Instance_{port}")
}

/// RAII guard owning an acquired per-instance Win32 mutex.
#[derive(Debug)]
pub struct InstanceMutex {
    handle: OwnedHandle,
}

impl InstanceMutex {
    /// Attempts to acquire `Local\ShihabMehediIDM_Instance_<port>`, waiting up to `wait_ms`
    /// milliseconds if another instance currently owns it.
    ///
    /// Treats both `ERROR_ALREADY_EXISTS (183)` and `ERROR_ACCESS_DENIED (5)` (different IL owner)
    /// as already running, returning `Ok(None)` if not acquired before `wait_ms` elapses.
    pub fn try_acquire(port: u16, wait_ms: u64) -> Win32Result<Option<Self>> {
        Self::try_acquire_named(&instance_mutex_name(port), wait_ms)
    }

    /// Attempts to acquire a named Win32 mutex with initial ownership, polling up to `wait_ms`.
    pub fn try_acquire_named(name: &str, wait_ms: u64) -> Win32Result<Option<Self>> {
        let name_wide = str_to_wide_null(name)?;
        let deadline = Instant::now() + Duration::from_millis(wait_ms);

        loop {
            // SAFETY: `name_wide` is NUL-terminated UTF-16; `lpMutexAttributes` is NULL.
            let raw = unsafe { CreateMutexW(ptr::null(), 1, name_wide.as_ptr()) };
            if raw.is_null() {
                // SAFETY: Captures Win32 error code immediately after `CreateMutexW`.
                let err = unsafe { GetLastError() };
                if err != ERROR_ACCESS_DENIED {
                    return Err(Win32Error::from_win32_code("CreateMutexW", err));
                }
            } else {
                // SAFETY: Captures `ERROR_ALREADY_EXISTS` vs fresh creation immediately.
                let err = unsafe { GetLastError() };
                let owned = OwnedHandle::new("CreateMutexW", raw)?;
                if err != ERROR_ALREADY_EXISTS {
                    return Ok(Some(Self { handle: owned }));
                }
                // Drop `owned` before sleeping so we don't keep a non-owning reference open.
            }

            if wait_ms == 0 || Instant::now() >= deadline {
                return Ok(None);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            std::thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }
}

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was freshly created with `bInitialOwner = TRUE`.
        unsafe {
            ReleaseMutex(self.handle.as_raw());
        }
    }
}

/// Checks whether a named Win32 mutex is currently open/active.
///
/// Treats `ERROR_ACCESS_DENIED (5)` from `OpenMutexW(SYNCHRONIZE, ...)` as active (`true`)
/// so a Medium-IL process accurately detects a mutex owned by an elevated installer (Trap 10).
pub fn is_named_mutex_active(name: &str) -> bool {
    let Ok(name_wide) = str_to_wide_null(name) else {
        return false;
    };
    // SAFETY: `name_wide` is NUL-terminated UTF-16.
    let raw = unsafe { OpenMutexW(SYNCHRONIZE, 0, name_wide.as_ptr()) };
    if let Some(_guard) = OwnedHandle::from_non_null(raw) {
        return true;
    }
    // SAFETY: Reads error set by `OpenMutexW`.
    let err = unsafe { GetLastError() };
    err == ERROR_ACCESS_DENIED && err != ERROR_FILE_NOT_FOUND
}

/// Returns `true` if `Local\ShihabMehediIDM_InstallerActive` exists or returns `ERROR_ACCESS_DENIED`.
pub fn is_installer_mutex_active() -> bool {
    is_named_mutex_active(INSTALLER_ACTIVE_MUTEX_NAME)
}

/// RAII guard owning `Local\ShihabMehediIDM_InstallerActive`.
#[derive(Debug)]
pub struct InstallerMutexGuard {
    handle: OwnedHandle,
}

impl Drop for InstallerMutexGuard {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was created with `bInitialOwner = TRUE`.
        unsafe {
            ReleaseMutex(self.handle.as_raw());
        }
    }
}

struct LocalFreeAcl(*mut ACL);

impl Drop for LocalFreeAcl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `SetEntriesInAclW`.
            unsafe {
                LocalFree(self.0.cast());
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn well_known_sid(kind: i32) -> Win32Result<Vec<u32>> {
    let mut size = SECURITY_MAX_SID_SIZE;
    // `Vec<u32>` guarantees 4-byte `SID` alignment for `PSID`.
    let mut buf = vec![0u32; (size as usize).div_ceil(std::mem::size_of::<u32>())];
    // SAFETY: `buf` is 4-byte aligned with `size` writable bytes for `CreateWellKnownSid`.
    let ok =
        unsafe { CreateWellKnownSid(kind, ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
    if ok == 0 {
        return Err(Win32Error::from_last_error("CreateWellKnownSid"));
    }
    buf.truncate((size as usize).div_ceil(std::mem::size_of::<u32>()));
    Ok(buf)
}

/// Acquires `Local\ShihabMehediIDM_InstallerActive` with a cross-IL readable DACL
/// (`AuthenticatedUser: SYNCHRONIZE | READ_CONTROL`, `Administrators: MUTEX_ALL_ACCESS`,
/// `LocalSystem: MUTEX_ALL_ACCESS`), returning `Ok(None)` if already held.
pub fn acquire_installer_mutex() -> Win32Result<Option<InstallerMutexGuard>> {
    let name_wide = str_to_wide_null(INSTALLER_ACTIVE_MUTEX_NAME)?;

    if let Ok((mut auth_sid, mut admin_sid, mut sys_sid)) = (|| -> Win32Result<_> {
        Ok((
            well_known_sid(WinAuthenticatedUserSid)?,
            well_known_sid(WinBuiltinAdministratorsSid)?,
            well_known_sid(WinLocalSystemSid)?,
        ))
    })() {
        let eas = [
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: SYNCHRONIZE | READ_CONTROL_RIGHT,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: 0,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: 0,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: auth_sid.as_mut_ptr().cast(),
                },
            },
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: MUTEX_ALL_ACCESS,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: 0,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: 0,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: admin_sid.as_mut_ptr().cast(),
                },
            },
            EXPLICIT_ACCESS_W {
                grfAccessPermissions: MUTEX_ALL_ACCESS,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: 0,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: 0,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                    ptstrName: sys_sid.as_mut_ptr().cast(),
                },
            },
        ];

        let mut pacl: *mut ACL = ptr::null_mut();
        // SAFETY: `eas` holds valid well-known SID pointers for the duration of `SetEntriesInAclW`.
        let acl_err =
            unsafe { SetEntriesInAclW(eas.len() as u32, eas.as_ptr(), ptr::null(), &mut pacl) };
        if acl_err == 0 {
            let _acl_guard = LocalFreeAcl(pacl);
            // SAFETY: Zeroed `SECURITY_DESCRIPTOR` initialized via `InitializeSecurityDescriptor`.
            let mut sd: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
            let sd_ptr = (&mut sd as *mut SECURITY_DESCRIPTOR).cast::<std::ffi::c_void>()
                as PSECURITY_DESCRIPTOR;
            // SAFETY: `sd_ptr` points to valid `SECURITY_DESCRIPTOR` storage and `pacl` stays alive.
            if unsafe { InitializeSecurityDescriptor(sd_ptr, 1) } != 0
                && unsafe { SetSecurityDescriptorDacl(sd_ptr, 1, pacl, 0) } != 0
            {
                let sa = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: sd_ptr,
                    bInheritHandle: 0,
                };
                // SAFETY: `sa` and `name_wide` remain valid across `CreateMutexW`.
                let raw = unsafe { CreateMutexW(&sa, 1, name_wide.as_ptr()) };
                return finish_installer_mutex(raw);
            }
        }
    }

    // Fallback without custom security descriptor (matches C# CreateInstallerActiveMutex fallback)
    // SAFETY: `name_wide` is NUL-terminated UTF-16.
    let raw = unsafe { CreateMutexW(ptr::null(), 1, name_wide.as_ptr()) };
    finish_installer_mutex(raw)
}

fn finish_installer_mutex(
    raw: windows_sys::Win32::Foundation::HANDLE,
) -> Win32Result<Option<InstallerMutexGuard>> {
    if raw.is_null() {
        // SAFETY: Reads thread error set by `CreateMutexW`.
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            return Ok(None);
        }
        return Err(Win32Error::from_win32_code("CreateMutexW", err));
    }
    // SAFETY: Checks `ERROR_ALREADY_EXISTS` immediately after `CreateMutexW`.
    let err = unsafe { GetLastError() };
    let handle = OwnedHandle::new("CreateMutexW", raw)?;
    if err == ERROR_ALREADY_EXISTS {
        return Ok(None);
    }
    Ok(Some(InstallerMutexGuard { handle }))
}
