#![windows_subsystem = "windows"]

use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    let code = mhs_uninstall::run_uninstaller(&args);
    ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
}
