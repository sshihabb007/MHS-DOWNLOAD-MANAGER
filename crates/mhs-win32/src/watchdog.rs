use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, SYSTEMTIME, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, PAGE_READWRITE, SetProcessWorkingSetSizeEx, UnmapViewOfFile,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    WaitForSingleObject,
};

use crate::error::{OwnedHandle, Win32Error, Win32Result, str_to_wide_null};
use crate::fs_ops::has_reparse_point_in_path;

/// Fixed size of the named heartbeat file mapping (`4096` bytes).
pub const HEARTBEAT_MMF_SIZE_BYTES: usize = 4096;

/// .NET `DateTime.Ticks` at Unix epoch (`1970-01-01T00:00:00Z`).
const DOTNET_TICKS_AT_UNIX_EPOCH: u64 = 621_355_968_000_000_000;

/// Returns the named file mapping object name (`Local\ShihabMehediIDM_HB_<pid>`).
pub fn heartbeat_mapping_name(pid: u32) -> String {
    format!(r"Local\ShihabMehediIDM_HB_{pid}")
}

/// Returns current UTC time in 100-nanosecond .NET `DateTime.Ticks`.
pub fn current_utc_dotnet_ticks() -> u64 {
    let since_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let ticks_100ns = (since_unix.as_nanos() / 100) as u64;
    DOTNET_TICKS_AT_UNIX_EPOCH.saturating_add(ticks_100ns)
}

struct MappedViewGuard {
    addr: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl std::fmt::Debug for MappedViewGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MappedViewGuard")
            .field("addr", &self.addr.Value)
            .finish()
    }
}

// SAFETY: Page-aligned mapped view inside process address space; synchronization uses atomics.
unsafe impl Send for MappedViewGuard {}
// SAFETY: Shared access performs atomic 64-bit load/store on the aligned slot at offset 0.
unsafe impl Sync for MappedViewGuard {}

impl MappedViewGuard {
    fn new(addr: MEMORY_MAPPED_VIEW_ADDRESS) -> Win32Result<Self> {
        if addr.Value.is_null() {
            return Err(Win32Error::from_last_error("MapViewOfFile"));
        }
        Ok(Self { addr })
    }

    fn as_atomic_u64(&self) -> &AtomicU64 {
        // SAFETY: `MapViewOfFile` base addresses are allocation-granularity (64 KiB) aligned,
        // so offset 0 satisfies `AtomicU64` alignment and spans at least 8 valid mapped bytes.
        unsafe { &*(self.addr.Value.cast::<AtomicU64>()) }
    }
}

impl Drop for MappedViewGuard {
    fn drop(&mut self) {
        if !self.addr.Value.is_null() {
            // SAFETY: `self.addr` was returned by `MapViewOfFile`.
            unsafe {
                UnmapViewOfFile(self.addr);
            }
            self.addr.Value = ptr::null_mut();
        }
    }
}

/// RAII wrapper around `Local\ShihabMehediIDM_HB_<pid>` 4096-byte Named File Mapping
/// storing an 8-byte little-endian UTC ticks heartbeat at offset `0`.
#[derive(Debug)]
pub struct HeartbeatMapping {
    // Field drop order matters: `view` unmaps BEFORE `_mapping` closes the section handle.
    view: MappedViewGuard,
    writable: bool,
    _mapping: OwnedHandle,
}

impl HeartbeatMapping {
    /// Creates or opens the read-write 4096-byte named heartbeat mapping for `pid`.
    pub fn create(pid: u32) -> Win32Result<Self> {
        let name_w = str_to_wide_null(&heartbeat_mapping_name(pid))?;
        // SAFETY: Anonymous paging-file backed section (`INVALID_HANDLE_VALUE`) sized 4096 bytes.
        let raw_map = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                0,
                HEARTBEAT_MMF_SIZE_BYTES as u32,
                name_w.as_ptr(),
            )
        };
        let mapping = OwnedHandle::new("CreateFileMappingW", raw_map)?;
        // SAFETY: Maps at least 8 bytes read/write from offset 0.
        let addr =
            unsafe { MapViewOfFile(mapping.as_raw(), FILE_MAP_WRITE | FILE_MAP_READ, 0, 0, 8) };
        let view = MappedViewGuard::new(addr)?;
        Ok(Self {
            view,
            writable: true,
            _mapping: mapping,
        })
    }

    /// Opens an existing named heartbeat mapping for `pid` in read-only mode.
    pub fn open_readonly(pid: u32) -> Win32Result<Self> {
        let name_w = str_to_wide_null(&heartbeat_mapping_name(pid))?;
        // SAFETY: Opens existing named mapping with `FILE_MAP_READ`.
        let raw_map = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name_w.as_ptr()) };
        let mapping = OwnedHandle::new("OpenFileMappingW", raw_map)?;
        // SAFETY: Maps 8 bytes read-only from offset 0.
        let addr = unsafe { MapViewOfFile(mapping.as_raw(), FILE_MAP_READ, 0, 0, 8) };
        let view = MappedViewGuard::new(addr)?;
        Ok(Self {
            view,
            writable: false,
            _mapping: mapping,
        })
    }

    /// Atomically writes `ticks` (in little-endian 8-byte layout on x86_64) at offset `0`.
    pub fn write_ticks(&self, ticks: u64) -> Win32Result<()> {
        if !self.writable {
            return Err(Win32Error::InvalidArgument(
                "heartbeat mapping is read-only".to_string(),
            ));
        }
        self.view.as_atomic_u64().store(ticks, Ordering::Release);
        Ok(())
    }

    /// Writes `current_utc_dotnet_ticks()` and returns the written tick timestamp.
    pub fn write_now(&self) -> Win32Result<u64> {
        let ticks = current_utc_dotnet_ticks();
        self.write_ticks(ticks)?;
        Ok(ticks)
    }

    /// Atomically reads the 8-byte little-endian ticks value at offset `0`.
    pub fn read_ticks(&self) -> u64 {
        self.view.as_atomic_u64().load(Ordering::Acquire)
    }
}

fn replace_case_insensitive_literal(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_string();
    }
    let needle_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_lower.is_empty() {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut byte_pos = 0usize;
    while byte_pos < input.len() {
        let tail = &input[byte_pos..];
        let mut matched_end: Option<usize> = None;
        let mut n_idx = 0usize;
        for (rel_byte, ch) in tail.char_indices() {
            let mut ok = true;
            for lc in ch.to_lowercase() {
                if needle_lower.get(n_idx) != Some(&lc) {
                    ok = false;
                    break;
                }
                n_idx += 1;
            }
            if !ok {
                break;
            }
            if n_idx == needle_lower.len() {
                matched_end = Some(byte_pos + rel_byte + ch.len_utf8());
                break;
            }
        }

        if let Some(end) = matched_end {
            out.push_str(replacement);
            byte_pos = end;
        } else if let Some(ch) = tail.chars().next() {
            out.push(ch);
            byte_pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_header_token(input: &str, header_prefix_ci: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;

    while pos < input.len() {
        let tail = &input[pos..];
        if tail
            .get(..header_prefix_ci.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(header_prefix_ci))
        {
            // Keep exact original header casing and trailing spaces before token value.
            let mut val_start = pos + header_prefix_ci.len();
            while let Some(ch) = input[val_start..].chars().next() {
                if ch == ' ' || ch == '\t' {
                    val_start += ch.len_utf8();
                } else {
                    break;
                }
            }
            let mut val_end = val_start;
            while let Some(ch) = input[val_end..].chars().next() {
                if ch.is_whitespace() {
                    break;
                }
                val_end += ch.len_utf8();
            }
            out.push_str(&input[pos..val_start]);
            if val_end > val_start {
                out.push_str("<REDACTED>");
                pos = val_end;
            } else {
                pos = val_start;
            }
            continue;
        }
        if let Some(ch) = tail.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_bearer_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < input.len() {
        let tail = &input[pos..];
        if tail
            .get(..13)
            .is_some_and(|p| p.eq_ignore_ascii_case("authorization"))
        {
            let mut cursor = pos + 13;
            while let Some(ch) = input[cursor..].chars().next() {
                if ch == ' ' || ch == '\t' {
                    cursor += ch.len_utf8();
                } else {
                    break;
                }
            }
            if input[cursor..].starts_with(':') {
                cursor += 1;
                while let Some(ch) = input[cursor..].chars().next() {
                    if ch == ' ' || ch == '\t' {
                        cursor += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if input[cursor..]
                    .get(..6)
                    .is_some_and(|p| p.eq_ignore_ascii_case("bearer"))
                {
                    let after_bearer = cursor + 6;
                    let mut val_start = after_bearer;
                    while let Some(ch) = input[val_start..].chars().next() {
                        if ch == ' ' || ch == '\t' {
                            val_start += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if val_start > after_bearer {
                        let mut val_end = val_start;
                        while let Some(ch) = input[val_end..].chars().next() {
                            if ch.is_whitespace() {
                                break;
                            }
                            val_end += ch.len_utf8();
                        }
                        if val_end > val_start {
                            out.push_str(&input[pos..val_start]);
                            out.push_str("<REDACTED>");
                            pos = val_end;
                            continue;
                        }
                    }
                }
            }
        }
        if let Some(ch) = tail.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_url_userinfo_passwords(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < input.len() {
        let tail = &input[pos..];
        let matched_scheme_len = ["https://", "http://", "ftps://", "ftp://"]
            .into_iter()
            .find(|s| {
                tail.get(..s.len())
                    .is_some_and(|p| p.eq_ignore_ascii_case(s))
            })
            .map(str::len);

        if let Some(scheme_len) = matched_scheme_len {
            let auth_start = pos + scheme_len;
            let rest = &input[auth_start..];
            let auth_end_rel = rest
                .char_indices()
                .find(|&(_, c)| c == '/' || c.is_whitespace())
                .map_or(rest.len(), |(i, _)| i);
            let auth = &rest[..auth_end_rel];
            if let Some(at_rel) = auth.rfind('@')
                && let Some(colon_rel) = auth[..at_rel].find(':')
            {
                let pass_start = auth_start + colon_rel + 1;
                let pass_end = auth_start + at_rel;
                out.push_str(&input[pos..pass_start]);
                out.push_str("<REDACTED>@");
                pos = pass_end + 1;
                continue;
            }
        }

        if let Some(ch) = tail.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_query_tokens(input: &str) -> String {
    const KEYS: [&str; 6] = [
        "token=",
        "api_key=",
        "apikey=",
        "auth=",
        "sig=",
        "password=",
    ];
    let mut out = String::with_capacity(input.len());
    let mut pos = 0usize;
    while pos < input.len() {
        let tail = &input[pos..];
        if (tail.starts_with('?') || tail.starts_with('&'))
            && let Some(key_len) = KEYS
                .into_iter()
                .find(|k| {
                    tail[1..]
                        .get(..k.len())
                        .is_some_and(|p| p.eq_ignore_ascii_case(k))
                })
                .map(str::len)
        {
            let val_start = pos + 1 + key_len;
            let mut val_end = val_start;
            while let Some(ch) = input[val_end..].chars().next() {
                if ch == '&' || ch.is_whitespace() {
                    break;
                }
                val_end += ch.len_utf8();
            }
            if val_end > val_start {
                out.push_str(&input[pos..val_start]);
                out.push_str("<REDACTED>");
                pos = val_end;
                continue;
            }
        }
        if let Some(ch) = tail.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Scrubs user profile paths, Windows usernames, Bearer tokens, Bridge tokens, URL passwords,
/// and query secrets from watchdog crash/freeze reports (`ShihabCrashMonitor.ScrubSensitivePaths`).
pub fn scrub_sensitive_text(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let mut result = raw.to_string();
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.is_empty()
    {
        result = replace_case_insensitive_literal(&result, &profile, "<USERPROFILE>");
    }
    if let Ok(user) = std::env::var("USERNAME")
        && user.chars().count() >= 3
    {
        let pattern = format!(r"\Users\{user}");
        result = replace_case_insensitive_literal(&result, &pattern, r"\Users\<USER>");
    }
    result = redact_bearer_header(&result);
    result = redact_header_token(&result, "X-MHS-Bridge-Token:");
    result = redact_url_userinfo_passwords(&result);
    result = redact_query_tokens(&result);
    result
}

fn format_local_timestamp() -> (String, String) {
    // SAFETY: `SYSTEMTIME` is C POD populated by `GetLocalTime`.
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: Populates local system time fields without heap allocation.
    unsafe {
        GetLocalTime(&mut st);
    }
    let file_ts = format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let human_ts = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    (file_ts, human_ts)
}

/// Out-of-process crash & freeze watchdog monitoring `parent_pid` until it exits.
///
/// Mirrors `ShihabCrashMonitor.RunOutOfProcessWatchdog`: trims working set RAM, polls parent exit
/// every 5 s, detects >=30 s UI heartbeat stalls via `Local\ShihabMehediIDM_HB_<pid>`, and
/// writes scrubbed crash logs + `dirty_shutdown.marker` on non-zero or unclean exit.
pub fn run_crash_watchdog(parent_pid: u32, data_dir: &Path) -> i32 {
    if parent_pid == 0 || data_dir.as_os_str().is_empty() || has_reparse_point_in_path(data_dir) {
        return 0;
    }

    // Trim idle watchdog working set RAM once at startup.
    // SAFETY: `usize::MAX` (`(SIZE_T)-1`) requests OS working-set trim on current process.
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(GetCurrentProcess(), usize::MAX, usize::MAX, 0);
    }

    let crash_dir = data_dir.join("crashes");
    if has_reparse_point_in_path(&crash_dir) || std::fs::create_dir_all(&crash_dir).is_err() {
        return 0;
    }

    let session_running = crash_dir.join("session.running");
    let dirty_marker = crash_dir.join("dirty_shutdown.marker");
    let heartbeat_file = crash_dir.join("heartbeat.tick");

    // SAFETY: Opens `parent_pid` for wait + exit code inspection.
    let raw_parent = unsafe {
        OpenProcess(
            SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            parent_pid,
        )
    };
    let Some(parent_handle) = OwnedHandle::from_non_null(raw_parent) else {
        return 0;
    };

    let mut hb_mapping = HeartbeatMapping::open_readonly(parent_pid).ok();
    let started_at = Instant::now();
    let mut freeze_reported = false;
    let mut last_seen_ticks: u64 = 0;

    loop {
        // SAFETY: `parent_handle` is a valid process handle with `SYNCHRONIZE`.
        let wait_res = unsafe { WaitForSingleObject(parent_handle.as_raw(), 5000) };
        if wait_res == WAIT_OBJECT_0 {
            break;
        }

        if started_at.elapsed() < Duration::from_secs(15) {
            continue;
        }

        if hb_mapping.is_none() {
            hb_mapping = HeartbeatMapping::open_readonly(parent_pid).ok();
        }
        let ticks = if let Some(ref map) = hb_mapping {
            map.read_ticks()
        } else if let Ok(text) = std::fs::read_to_string(&heartbeat_file) {
            text.trim().parse::<u64>().unwrap_or(0)
        } else {
            0
        };

        if ticks > 0 {
            if ticks != last_seen_ticks {
                last_seen_ticks = ticks;
                freeze_reported = false;
            }
            let now_ticks = current_utc_dotnet_ticks();
            let stall_secs = now_ticks.saturating_sub(ticks) as f64 / 10_000_000.0;
            if stall_secs >= 30.0 && !freeze_reported {
                freeze_reported = true;
                let (file_ts, human_ts) = format_local_timestamp();
                let freeze_file = crash_dir.join(format!("freeze_{file_ts}_watchdog.log"));
                let report = format!(
                    "MHS Download Manager Out-of-Process Freeze Watchdog Report\r\n\
                     Timestamp : {human_ts}\r\n\
                     PID       : {parent_pid}\r\n\
                     StallSec  : {stall_secs:.1}s without UI heartbeat\r\n\
                     Reason    : Monitored UI thread heartbeat stopped advancing.\r\n"
                );
                let _ = std::fs::write(&freeze_file, scrub_sensitive_text(&report));
            }
        }
    }

    let mut exit_code = 0u32;
    // SAFETY: `parent_handle` signaled exit and has `PROCESS_QUERY_LIMITED_INFORMATION`.
    unsafe {
        let _ = GetExitCodeProcess(parent_handle.as_raw(), &mut exit_code);
    }

    let parent_pid_str = parent_pid.to_string();
    let session_belongs_to_parent = if session_running.exists() {
        std::fs::read_to_string(&session_running)
            .ok()
            .is_some_and(|txt| {
                let t = txt.trim();
                t.is_empty() || t == parent_pid_str
            })
    } else {
        false
    };

    if exit_code != 0 || session_belongs_to_parent {
        if session_belongs_to_parent {
            let _ = std::fs::remove_file(&session_running);
        }
        let (file_ts, human_ts) = format_local_timestamp();
        let log_file = crash_dir.join(format!("crash_{file_ts}_watchdog.log"));
        let report = format!(
            "MHS Download Manager Out-of-Process Crash Watchdog Report\r\n\
             Timestamp : {human_ts}\r\n\
             ExitCode  : 0x{exit_code:08X} ({signed})\r\n\
             Reason    : Monitored main process exited abnormally without clean shutdown marker.\r\n",
            signed = exit_code as i32
        );
        let _ = std::fs::write(&log_file, scrub_sensitive_text(&report));
        let _ = std::fs::write(&dirty_marker, log_file.to_string_lossy().as_bytes());
    }

    0
}
