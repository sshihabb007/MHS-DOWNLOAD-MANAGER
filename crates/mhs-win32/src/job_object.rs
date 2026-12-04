use std::collections::BTreeMap;
use std::ffi::{OsString, c_void};
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, STILL_ACTIVE,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESHOWWINDOW,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::error::{OwnedHandle, Win32Error, Win32Result, path_to_wide_null, str_to_wide_null};
use crate::process::quote_windows_arg;

/// RAII Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (and optional
/// job memory limit) so dropping the object terminates all child and grandchild processes.
#[derive(Debug)]
pub struct ScopedJobObject {
    handle: OwnedHandle,
}

/// Child process spawned suspended inside a [`ScopedJobObject`] with explicit
/// `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` pipe inheritance (zero leaked sockets or handles).
#[derive(Debug)]
pub struct ManagedChild {
    pid: u32,
    process: OwnedHandle,
    stdin: Option<File>,
    stdout: Option<File>,
    stderr: Option<File>,
}

struct ProcThreadAttrListGuard {
    _backing: Vec<usize>,
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
    initialized: bool,
}

impl ProcThreadAttrListGuard {
    fn new(attribute_count: u32) -> Win32Result<Self> {
        let mut size: usize = 0;
        // SAFETY: Querying required byte size for `attribute_count` attributes.
        let _ = unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), attribute_count, 0, &mut size)
        };
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER && size == 0 {
            return Err(Win32Error::from_win32_code(
                "InitializeProcThreadAttributeList(size)",
                err,
            ));
        }

        let word_count = size.div_ceil(std::mem::size_of::<usize>()).max(1);
        let mut backing = vec![0usize; word_count];
        let attr_ptr = backing.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

        // SAFETY: `backing` is pointer-aligned and spans at least `size` bytes.
        if unsafe { InitializeProcThreadAttributeList(attr_ptr, attribute_count, 0, &mut size) }
            == 0
        {
            return Err(Win32Error::from_last_error(
                "InitializeProcThreadAttributeList",
            ));
        }

        Ok(Self {
            _backing: backing,
            ptr: attr_ptr,
            initialized: true,
        })
    }

    fn as_raw(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.ptr
    }
}

impl Drop for ProcThreadAttrListGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: `self.ptr` was initialized by `InitializeProcThreadAttributeList` and lives in `_backing`.
            unsafe {
                DeleteProcThreadAttributeList(self.ptr);
            }
            self.initialized = false;
        }
    }
}

fn create_pipe_pair() -> Win32Result<(OwnedHandle, OwnedHandle)> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: ptr::null_mut(),
        bInheritHandle: 0,
    };
    let mut read_h: HANDLE = ptr::null_mut();
    let mut write_h: HANDLE = ptr::null_mut();
    // SAFETY: Creates non-inheritable anonymous pipe; caller enables inheritance ONLY on child end.
    if unsafe { CreatePipe(&mut read_h, &mut write_h, &sa, 0) } == 0 {
        return Err(Win32Error::from_last_error("CreatePipe"));
    }
    let read_owned = OwnedHandle::new("CreatePipe(read)", read_h)?;
    let write_owned = OwnedHandle::new("CreatePipe(write)", write_h)?;
    Ok((read_owned, write_owned))
}

fn mark_inheritable(handle: &OwnedHandle) -> Win32Result<()> {
    // SAFETY: `handle` is an owned valid pipe handle.
    if unsafe { SetHandleInformation(handle.as_raw(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
        == 0
    {
        return Err(Win32Error::from_last_error(
            "SetHandleInformation(HANDLE_FLAG_INHERIT)",
        ));
    }
    Ok(())
}

#[derive(Eq, PartialEq)]
struct CaseInsensitiveKey(String);

impl Ord for CaseInsensitiveKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .to_lowercase()
            .cmp(&other.0.to_lowercase())
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for CaseInsensitiveKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn build_unicode_env_block(env_overrides: &[(String, String)]) -> Win32Result<Option<Vec<u16>>> {
    if env_overrides.is_empty() {
        return Ok(None);
    }

    let mut merged: BTreeMap<CaseInsensitiveKey, (OsString, OsString)> = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        let key_str = k.to_string_lossy().into_owned();
        merged.insert(CaseInsensitiveKey(key_str), (k, v));
    }

    for (k, v) in env_overrides {
        if k.is_empty() || k.contains('=') || k.contains('\0') {
            return Err(Win32Error::InvalidArgument(format!(
                "invalid environment variable key: {k:?}"
            )));
        }
        if v.contains('\0') {
            return Err(Win32Error::InvalidArgument(format!(
                "interior NUL in environment value for key {k:?}"
            )));
        }
        merged.insert(
            CaseInsensitiveKey(k.clone()),
            (OsString::from(k), OsString::from(v)),
        );
    }

    let mut block: Vec<u16> = Vec::with_capacity(4096);
    for (k, v) in merged.values() {
        block.extend(k.encode_wide());
        block.push(b'=' as u16);
        block.extend(v.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(Some(block))
}

impl ScopedJobObject {
    /// Creates a new anonymous Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub fn new() -> Win32Result<Self> {
        Self::create_with_limits(None)
    }

    /// Creates a new anonymous Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and
    /// `JOB_OBJECT_LIMIT_JOB_MEMORY` capped at `max_bytes`.
    pub fn with_memory_limit(max_bytes: usize) -> Win32Result<Self> {
        Self::create_with_limits(Some(max_bytes))
    }

    fn create_with_limits(max_memory_bytes: Option<usize>) -> Win32Result<Self> {
        // SAFETY: Creates an anonymous Win32 job object immediately wrapped in `OwnedHandle`.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        let handle = OwnedHandle::new("CreateJobObjectW", raw)?;

        // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a C POD struct.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(limit) = max_memory_bytes {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = limit;
        }

        // SAFETY: `info` matches `JobObjectExtendedLimitInformation`.
        let ok = unsafe {
            SetInformationJobObject(
                handle.as_raw(),
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(Win32Error::from_last_error("SetInformationJobObject"));
        }

        Ok(Self { handle })
    }

    /// Spawns `exe` with `CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT`
    /// and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` (inheriting ONLY stdin/stdout/stderr pipes),
    /// assigns the suspended process to this Job Object, and then calls `ResumeThread`.
    pub fn spawn_command_in_job(
        &self,
        exe: &Path,
        args: &[String],
        env_overrides: &[(String, String)],
        working_dir: Option<&Path>,
    ) -> Win32Result<ManagedChild> {
        let exe_wide = path_to_wide_null(exe)?;
        let exe_str = exe.to_str().ok_or_else(|| {
            Win32Error::PathUnsafe("non-UTF-8 executable path for CreateProcessW".to_string())
        })?;

        let mut cmd_str = quote_windows_arg(exe_str);
        for arg in args {
            cmd_str.push(' ');
            cmd_str.push_str(&quote_windows_arg(arg));
        }
        let mut cmd_wide = str_to_wide_null(&cmd_str)?;
        let wd_wide = working_dir.map(path_to_wide_null).transpose()?;
        let env_block = build_unicode_env_block(env_overrides)?;

        let (child_stdin_read, parent_stdin_write) = create_pipe_pair()?;
        let (parent_stdout_read, child_stdout_write) = create_pipe_pair()?;
        let (parent_stderr_read, child_stderr_write) = create_pipe_pair()?;

        mark_inheritable(&child_stdin_read)?;
        mark_inheritable(&child_stdout_write)?;
        mark_inheritable(&child_stderr_write)?;

        let handles_to_inherit: [HANDLE; 3] = [
            child_stdin_read.as_raw(),
            child_stdout_write.as_raw(),
            child_stderr_write.as_raw(),
        ];

        let attr_list = ProcThreadAttrListGuard::new(1)?;
        // SAFETY: `handles_to_inherit` stays alive and unmodified through `CreateProcessW`.
        let attr_ok = unsafe {
            UpdateProcThreadAttribute(
                attr_list.as_raw(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles_to_inherit.as_ptr().cast(),
                std::mem::size_of_val(&handles_to_inherit),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if attr_ok == 0 {
            return Err(Win32Error::from_last_error("UpdateProcThreadAttribute"));
        }

        // SAFETY: `STARTUPINFOEXW` is POD zeroed before setting `cb`, handles, flags, and attribute list.
        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
        si.StartupInfo.wShowWindow = SW_HIDE as u16;
        si.StartupInfo.hStdInput = handles_to_inherit[0];
        si.StartupInfo.hStdOutput = handles_to_inherit[1];
        si.StartupInfo.hStdError = handles_to_inherit[2];
        si.lpAttributeList = attr_list.as_raw();

        // SAFETY: `PROCESS_INFORMATION` receives newly created process/thread handles.
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let mut creation_flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT;
        let env_ptr = match &env_block {
            Some(block) => {
                creation_flags |= CREATE_UNICODE_ENVIRONMENT;
                block.as_ptr().cast::<c_void>()
            }
            None => ptr::null(),
        };

        // SAFETY: `exe_wide`, `cmd_wide`, `wd_wide`, `env_block`, `handles_to_inherit`, and `attr_list`
        // all remain valid across `CreateProcessW`; `bInheritHandles = 1` is scoped strictly to `HANDLE_LIST`.
        let created = unsafe {
            CreateProcessW(
                exe_wide.as_ptr(),
                cmd_wide.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                creation_flags,
                env_ptr,
                wd_wide.as_ref().map_or(ptr::null(), |w| w.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if created == 0 {
            return Err(Win32Error::from_last_error("CreateProcessW"));
        }

        // Wrap OS process & thread handles immediately before anything else can fail or unwind.
        let process = OwnedHandle::new("CreateProcessW(hProcess)", pi.hProcess)?;
        let thread = OwnedHandle::new("CreateProcessW(hThread)", pi.hThread)?;

        // Close parent copies of the child's pipe endpoints immediately.
        drop(child_stdin_read);
        drop(child_stdout_write);
        drop(child_stderr_write);

        // Assign to the Job Object BEFORE resuming the primary thread (zero grandchild escape race).
        // SAFETY: `self.handle` is a valid job object and `process` is suspended.
        if unsafe { AssignProcessToJobObject(self.handle.as_raw(), process.as_raw()) } == 0 {
            let err = Win32Error::from_last_error("AssignProcessToJobObject");
            // SAFETY: Terminates suspended process that could not enter the Job Object.
            unsafe {
                TerminateProcess(process.as_raw(), 1);
            }
            return Err(err);
        }

        // SAFETY: Process is now confined inside the Job Object; resume main thread.
        if unsafe { ResumeThread(thread.as_raw()) } == u32::MAX {
            let err = Win32Error::from_last_error("ResumeThread");
            // SAFETY: Terminates process whose main thread failed to resume.
            unsafe {
                TerminateProcess(process.as_raw(), 1);
            }
            return Err(err);
        }

        Ok(ManagedChild {
            pid: pi.dwProcessId,
            process,
            // SAFETY: Pipe handles are valid, unique, synchronous Win32 file handles.
            stdin: Some(unsafe {
                File::from_raw_handle(parent_stdin_write.into_raw() as RawHandle)
            }),
            stdout: Some(unsafe {
                File::from_raw_handle(parent_stdout_read.into_raw() as RawHandle)
            }),
            stderr: Some(unsafe {
                File::from_raw_handle(parent_stderr_read.into_raw() as RawHandle)
            }),
        })
    }

    /// Terminates every process (and grandchild) in this Job Object immediately with `exit_code`.
    pub fn terminate(&self, exit_code: u32) -> Win32Result<()> {
        // SAFETY: `self.handle` is an open job object handle.
        if unsafe { TerminateJobObject(self.handle.as_raw(), exit_code) } == 0 {
            return Err(Win32Error::from_last_error("TerminateJobObject"));
        }
        Ok(())
    }
}

impl Drop for ScopedJobObject {
    fn drop(&mut self) {
        // SAFETY: Explicitly terminates all processes in the job before `OwnedHandle` closes it.
        unsafe {
            TerminateJobObject(self.handle.as_raw(), 1);
        }
    }
}

impl ManagedChild {
    /// Returns the child's Win32 process ID (`dwProcessId`).
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Takes ownership of the child's stdin write pipe handle.
    pub fn take_stdin(&mut self) -> Option<File> {
        self.stdin.take()
    }

    /// Takes ownership of the child's stdout read pipe handle.
    pub fn take_stdout(&mut self) -> Option<File> {
        self.stdout.take()
    }

    /// Takes ownership of the child's stderr read pipe handle.
    pub fn take_stderr(&mut self) -> Option<File> {
        self.stderr.take()
    }

    /// Waits indefinitely for the child process to exit and returns its exit code.
    pub fn wait(&mut self) -> Win32Result<u32> {
        match self.wait_timeout(windows_sys::Win32::System::Threading::INFINITE)? {
            Some(code) => Ok(code),
            None => Err(Win32Error::InvalidHandle("WaitForSingleObject(INFINITE)")),
        }
    }

    /// Waits up to `timeout_ms` milliseconds for the child process to exit.
    pub fn wait_timeout(&mut self, timeout_ms: u32) -> Win32Result<Option<u32>> {
        // SAFETY: `self.process` is a valid process handle.
        let wait_res = unsafe { WaitForSingleObject(self.process.as_raw(), timeout_ms) };
        match wait_res {
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                // SAFETY: `self.process` has signaled exit; reads exit code.
                if unsafe { GetExitCodeProcess(self.process.as_raw(), &mut code) } == 0 {
                    return Err(Win32Error::from_last_error("GetExitCodeProcess"));
                }
                Ok(Some(code))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(Win32Error::from_last_error("WaitForSingleObject")),
        }
    }

    /// Polls whether the child has exited without blocking.
    pub fn try_wait(&mut self) -> Win32Result<Option<u32>> {
        let mut code = 0u32;
        // SAFETY: `self.process` is a valid process handle.
        if unsafe { GetExitCodeProcess(self.process.as_raw(), &mut code) } == 0 {
            return Err(Win32Error::from_last_error("GetExitCodeProcess"));
        }
        if code == STILL_ACTIVE as u32 {
            Ok(None)
        } else {
            Ok(Some(code))
        }
    }

    /// Terminates this specific child process via `TerminateProcess`.
    pub fn kill(&mut self) -> Win32Result<()> {
        // SAFETY: `self.process` is a valid process handle.
        if unsafe { TerminateProcess(self.process.as_raw(), 1) } == 0 {
            return Err(Win32Error::from_last_error("TerminateProcess"));
        }
        Ok(())
    }
}
