use std::ptr;

use windows_sys::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    SetSuspendState,
};
use windows_sys::Win32::System::Threading::{
    CancelWaitableTimer, CreateWaitableTimerW, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT,
    REASON_CONTEXT_0, SetWaitableTimer,
};

use crate::error::{OwnedHandle, Win32Error, Win32Result, str_to_wide_null};

const POWER_REQUEST_CONTEXT_VERSION: u32 = 0;

const UNIX_EPOCH_TO_WINDOWS_FILETIME_SECS: i64 = 11_644_473_600;

/// Handle-scoped Windows system sleep prevention guard (`PowerCreateRequest` +
/// `PowerSetRequest(PowerRequestSystemRequired)`).
///
/// Unlike `SetThreadExecutionState`, kernel power request handles have **zero OS-thread
/// affinity**, so acquiring on one Tokio worker thread and dropping on another never leaks
/// or drops sleep locks prematurely (Trap 3).
#[derive(Debug)]
pub struct PowerAwakeGuard {
    handle: OwnedHandle,
}

impl PowerAwakeGuard {
    /// Creates and activates a `PowerRequestSystemRequired` kernel power request.
    pub fn acquire(reason: &str) -> Win32Result<Self> {
        let mut reason_wide = str_to_wide_null(reason)?;
        let ctx = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason_wide.as_mut_ptr(),
            },
        };

        // SAFETY: `ctx` and `reason_wide` live across `PowerCreateRequest`.
        let raw = unsafe { PowerCreateRequest(&ctx) };
        let handle = OwnedHandle::new("PowerCreateRequest", raw)?;

        // SAFETY: `handle` is a valid power request handle; if `PowerSetRequest` fails,
        // `handle` closes automatically on drop.
        if unsafe { PowerSetRequest(handle.as_raw(), PowerRequestSystemRequired) } == 0 {
            return Err(Win32Error::from_last_error("PowerSetRequest"));
        }
        Ok(Self { handle })
    }
}

impl Drop for PowerAwakeGuard {
    fn drop(&mut self) {
        // SAFETY: Clears the active `PowerRequestSystemRequired` before `OwnedHandle` closes `hRequest`.
        unsafe {
            PowerClearRequest(self.handle.as_raw(), PowerRequestSystemRequired);
        }
    }
}

/// Owned handle to a Win32 waitable resume timer created by [`schedule_wake_timer`].
#[derive(Debug)]
pub struct WakeTimerHandle {
    handle: OwnedHandle,
}

impl WakeTimerHandle {
    /// Cancels and closes the waitable timer.
    pub fn cancel(self) {
        // SAFETY: `self.handle` is a valid waitable timer handle.
        unsafe {
            CancelWaitableTimer(self.handle.as_raw());
        }
        drop(self.handle);
    }
}

/// Schedules a Windows wake-capable timer (`fResume = TRUE`) for `utc_epoch_secs`
/// (seconds since Unix epoch `1970-01-01T00:00:00Z`).
pub fn schedule_wake_timer(utc_epoch_secs: i64) -> Win32Result<WakeTimerHandle> {
    let win_secs = utc_epoch_secs
        .checked_add(UNIX_EPOCH_TO_WINDOWS_FILETIME_SECS)
        .ok_or_else(|| Win32Error::InvalidArgument("wake timestamp overflow".to_string()))?;
    if win_secs <= 0 {
        return Err(Win32Error::InvalidArgument(
            "wake timestamp precedes Windows FILETIME epoch".to_string(),
        ));
    }
    let due_time_100ns = win_secs
        .checked_mul(10_000_000)
        .ok_or_else(|| Win32Error::InvalidArgument("wake timestamp 100ns overflow".to_string()))?;

    // SAFETY: Creates an anonymous manual-reset waitable timer.
    let raw = unsafe { CreateWaitableTimerW(ptr::null(), 1, ptr::null()) };
    let handle = OwnedHandle::new("CreateWaitableTimerW", raw)?;

    // SAFETY: `due_time_100ns > 0` specifies absolute UTC FILETIME with `fResume = TRUE`.
    let ok = unsafe { SetWaitableTimer(handle.as_raw(), &due_time_100ns, 0, None, ptr::null(), 1) };
    if ok == 0 {
        return Err(Win32Error::from_last_error("SetWaitableTimer"));
    }

    Ok(WakeTimerHandle { handle })
}

/// Requests system sleep (`hibernate = false`) or hibernation (`hibernate = true`) via `SetSuspendState`.
pub fn suspend_system(hibernate: bool) -> Win32Result<()> {
    // SAFETY: Standard Win32 `SetSuspendState(bHibernate, bForce=FALSE, bWakeupEventsDisabled=FALSE)`.
    let ok = unsafe { SetSuspendState(u8::from(hibernate), 0, 0) };
    if ok == 0 {
        return Err(Win32Error::from_last_error("SetSuspendState"));
    }
    Ok(())
}
