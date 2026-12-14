//! Shared Unix terminal handling for the setup screen (Linux and macOS).

use std::io;

pub struct RawMode {
    original: libc::termios,
}

pub fn setup_raw_enter() -> Option<RawMode> {
    let mut original: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(0, &mut original) } != 0 {
        return None;
    }
    let mut raw = original;
    raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
    raw.c_cc[libc::VMIN] = 0;
    raw.c_cc[libc::VTIME] = 1;
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } != 0 {
        return None;
    }
    Some(RawMode { original })
}

pub fn setup_raw_leave(mode: &RawMode) {
    unsafe {
        libc::tcsetattr(0, libc::TCSANOW, &mode.original);
    }
}

pub fn read_stdin(buf: &mut [u8]) -> Option<usize> {
    loop {
        let n = unsafe {
            libc::read(
                0,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len() as libc::size_t,
            )
        };
        if n < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        return Some(n as usize);
    }
}
