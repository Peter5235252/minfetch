//! Platform-specific system readers.
//!
//! Every backend exposes the same set of functions to `main.rs`. Linux reads
//! /proc and /sys directly, macOS uses sysctl/IOKit/CoreGraphics, and Windows
//! calls the Win32 API and the registry. Fields that do not exist on a
//! platform simply return `None` and are omitted from the report.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{read_stdin, setup_raw_enter, setup_raw_leave, RawMode};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("minfetch supports Linux, macOS and Windows");

/// Enable whatever console setup the platform needs before any output.
#[cfg(unix)]
pub(crate) fn init() {}

#[cfg(unix)]
pub(crate) fn io_error_name(err: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match err.raw_os_error() {
        Some(code) if code == libc::EACCES || code == libc::EPERM => "AccessDenied".to_string(),
        Some(code) if code == libc::ENOENT => "FileNotFound".to_string(),
        Some(code) if code == libc::EROFS => "ReadOnlyFileSystem".to_string(),
        Some(code) if code == libc::ENOSPC => "NoSpaceLeft".to_string(),
        Some(code) if code == libc::ENOTDIR => "NotDir".to_string(),
        Some(code) if code == libc::EEXIST => "PathAlreadyExists".to_string(),
        _ => match err.kind() {
            ErrorKind::PermissionDenied => "AccessDenied".to_string(),
            ErrorKind::NotFound => "FileNotFound".to_string(),
            _ => format!("{:?}", err.kind()),
        },
    }
}
