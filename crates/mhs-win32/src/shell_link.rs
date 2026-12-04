use std::path::{Path, PathBuf};
use std::ptr;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHCNE_ASSOCCHANGED, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_FLUSH, SHCNF_IDLIST,
    SHCNF_PATHW, SHChangeNotify, SLGP_RAWPATH, ShellLink,
};
use windows::core::{Interface, PCWSTR};

use crate::error::{
    Win32Error, Win32Result, path_to_wide_null, str_to_wide_null, wide_slice_to_string,
};
use crate::fs_ops::{get_long_path_no_verbatim, has_reparse_point_in_path};

/// Parameters for creating or updating a Windows `.lnk` Shell shortcut via COM `IShellLinkW`.
#[derive(Debug, Clone)]
pub struct ShortcutSpec<'a> {
    pub target_path: &'a Path,
    pub arguments: &'a str,
    pub working_dir: Option<&'a Path>,
    pub description: &'a str,
    pub icon_path: Option<&'a Path>,
    pub icon_index: i32,
}

struct ComApartmentGuard {
    should_uninit: bool,
}

impl ComApartmentGuard {
    fn initialize() -> Win32Result<Self> {
        // SAFETY: Initializes COM apartment for the calling thread; `RPC_E_CHANGED_MODE` means
        // the thread already initialized COM in another mode and does not own an extra init ref.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(Win32Error::from_hresult("CoInitializeEx", hr.0))
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired 1:1 with successful `CoInitializeEx` on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn map_com_err(op: &'static str, err: windows::core::Error) -> Win32Error {
    Win32Error::from_hresult(op, err.code().0)
}

/// Creates or updates a `.lnk` shortcut at `lnk_path` using COM `IShellLinkW` + `IPersistFile`.
///
/// Refuses paths containing NTFS reparse points or junctions.
pub fn create_or_update_shortcut(lnk_path: &Path, spec: &ShortcutSpec<'_>) -> Win32Result<()> {
    if has_reparse_point_in_path(lnk_path) {
        return Err(Win32Error::ReparsePointDetected(
            lnk_path.to_string_lossy().into_owned(),
        ));
    }

    let lnk_w = path_to_wide_null(lnk_path)?;
    let target_w = path_to_wide_null(spec.target_path)?;
    let args_w = (!spec.arguments.is_empty())
        .then(|| str_to_wide_null(spec.arguments))
        .transpose()?;
    let wd_w = spec.working_dir.map(path_to_wide_null).transpose()?;
    let desc_w = (!spec.description.is_empty())
        .then(|| str_to_wide_null(spec.description))
        .transpose()?;
    let icon_w = spec.icon_path.map(path_to_wide_null).transpose()?;

    let _com = ComApartmentGuard::initialize()?;

    // SAFETY: COM apartment is active on this thread; `ShellLink` implements `IShellLinkW` & `IPersistFile`.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| map_com_err("CoCreateInstance(ShellLink)", e))?;
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| map_com_err("IShellLinkW::SetPath", e))?;
        if let Some(ref w) = args_w {
            link.SetArguments(PCWSTR(w.as_ptr()))
                .map_err(|e| map_com_err("IShellLinkW::SetArguments", e))?;
        }
        if let Some(ref w) = wd_w {
            link.SetWorkingDirectory(PCWSTR(w.as_ptr()))
                .map_err(|e| map_com_err("IShellLinkW::SetWorkingDirectory", e))?;
        }
        if let Some(ref w) = desc_w {
            link.SetDescription(PCWSTR(w.as_ptr()))
                .map_err(|e| map_com_err("IShellLinkW::SetDescription", e))?;
        }
        if let Some(ref w) = icon_w {
            link.SetIconLocation(PCWSTR(w.as_ptr()), spec.icon_index)
                .map_err(|e| map_com_err("IShellLinkW::SetIconLocation", e))?;
        }
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| map_com_err("IShellLinkW::cast::<IPersistFile>", e))?;
        persist
            .Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| map_com_err("IPersistFile::Save", e))?;
    }

    Ok(())
}

/// Reads the target path stored in an existing `.lnk` shortcut via `IShellLinkW::GetPath`.
pub fn try_get_shortcut_target_path(lnk_path: &Path) -> Win32Result<Option<PathBuf>> {
    if has_reparse_point_in_path(lnk_path) {
        return Err(Win32Error::ReparsePointDetected(
            lnk_path.to_string_lossy().into_owned(),
        ));
    }
    if !lnk_path.exists() {
        return Ok(None);
    }

    let lnk_w = path_to_wide_null(lnk_path)?;
    let _com = ComApartmentGuard::initialize()?;

    // SAFETY: COM apartment is initialized; loads existing `.lnk` read-only via `IPersistFile`.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| map_com_err("CoCreateInstance(ShellLink)", e))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| map_com_err("IShellLinkW::cast::<IPersistFile>", e))?;
        persist
            .Load(PCWSTR(lnk_w.as_ptr()), STGM_READ)
            .map_err(|e| map_com_err("IPersistFile::Load", e))?;

        let mut buf = vec![0u16; 1024];
        link.GetPath(&mut buf, ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .map_err(|e| map_com_err("IShellLinkW::GetPath(SLGP_RAWPATH)", e))?;
        let mut raw = wide_slice_to_string(&buf).trim().to_string();
        if raw.is_empty() {
            buf.fill(0);
            link.GetPath(&mut buf, ptr::null_mut(), 0)
                .map_err(|e| map_com_err("IShellLinkW::GetPath", e))?;
            raw = wide_slice_to_string(&buf).trim().to_string();
        }
        if raw.is_empty() {
            return Ok(None);
        }
        Ok(Some(get_long_path_no_verbatim(Path::new(&raw))?))
    }
}

/// Updates the icon location of `lnk_path` if its target resolves to `target_exe`.
pub fn refresh_shortcut_icon_location(
    lnk_path: &Path,
    target_exe: &Path,
    icon_index: i32,
) -> Win32Result<bool> {
    if has_reparse_point_in_path(lnk_path) {
        return Err(Win32Error::ReparsePointDetected(
            lnk_path.to_string_lossy().into_owned(),
        ));
    }
    if !lnk_path.exists() {
        return Ok(false);
    }

    let norm_exe = get_long_path_no_verbatim(target_exe)?;
    let lnk_w = path_to_wide_null(lnk_path)?;
    let exe_w = path_to_wide_null(&norm_exe)?;
    let _com = ComApartmentGuard::initialize()?;

    // SAFETY: COM apartment initialized; loads `.lnk`, checks target, updates icon & saves if matched.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| map_com_err("CoCreateInstance(ShellLink)", e))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| map_com_err("IShellLinkW::cast::<IPersistFile>", e))?;
        persist
            .Load(PCWSTR(lnk_w.as_ptr()), STGM_READ)
            .map_err(|e| map_com_err("IPersistFile::Load", e))?;

        let mut buf = vec![0u16; 1024];
        link.GetPath(&mut buf, ptr::null_mut(), 0)
            .map_err(|e| map_com_err("IShellLinkW::GetPath", e))?;
        let current = wide_slice_to_string(&buf).trim().to_string();
        if current.is_empty() {
            return Ok(false);
        }
        let norm_current = get_long_path_no_verbatim(Path::new(&current))?;
        if norm_current
            .to_string_lossy()
            .eq_ignore_ascii_case(&norm_exe.to_string_lossy())
        {
            link.SetIconLocation(PCWSTR(exe_w.as_ptr()), icon_index)
                .map_err(|e| map_com_err("IShellLinkW::SetIconLocation", e))?;
            persist
                .Save(PCWSTR(lnk_w.as_ptr()), true)
                .map_err(|e| map_com_err("IPersistFile::Save", e))?;
            return Ok(true);
        }
    }

    Ok(false)
}

/// Notifies Windows Explorer Shell of updated shortcut files, directories, and associations
/// via `SHChangeNotify`.
pub fn notify_shell_icon_cache(updated_files: &[&Path], updated_dirs: &[&Path]) {
    for &fp in updated_files {
        if let Ok(wide) = path_to_wide_null(fp) {
            // SAFETY: `wide` is NUL-terminated UTF-16 path matching `SHCNF_PATHW`.
            unsafe {
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW | SHCNF_FLUSH,
                    Some(wide.as_ptr().cast()),
                    None,
                );
            }
        }
    }
    for &dp in updated_dirs {
        if let Ok(wide) = path_to_wide_null(dp) {
            // SAFETY: `wide` is NUL-terminated UTF-16 directory path matching `SHCNF_PATHW`.
            unsafe {
                SHChangeNotify(
                    SHCNE_UPDATEDIR,
                    SHCNF_PATHW | SHCNF_FLUSH,
                    Some(wide.as_ptr().cast()),
                    None,
                );
            }
        }
    }
    // SAFETY: Notifies Shell of general association/icon refresh.
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None);
    }
}
