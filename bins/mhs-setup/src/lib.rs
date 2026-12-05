#![allow(unsafe_code)]

pub mod install_ops;
pub mod wizard_ui;

use std::ffi::OsString;

/// Main entry point for `Setup.exe` (both silent CLI / auto-update / uninstall modes and GUI wizard).
pub fn run_setup(args: &[OsString]) -> i32 {
    install_ops::run_setup_entry(args)
}
