//! stdout/stderr → logcat, so the shared code's `println!` shows up in
//! `adb logcat -s olink`.

use std::ffi::CString;

#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: libc::c_int, tag: *const libc::c_char, text: *const libc::c_char) -> libc::c_int;
}

const INFO: libc::c_int = 4;

pub fn write(msg: &str) {
    let tag = c"olink";
    let Ok(text) = CString::new(msg.replace('\0', "")) else { return };
    // SAFETY: both are valid NUL-terminated strings for the call's duration.
    unsafe {
        __android_log_write(INFO, tag.as_ptr(), text.as_ptr());
    }
}

/// Send everything written to fd 1 and 2 to logcat, line by line.
pub fn redirect_stdio() {
    use std::io::BufRead;
    use std::os::fd::FromRawFd;
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe() fills two fds; dup2 onto 1/2 is the documented way to redirect them.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return;
        }
        libc::dup2(fds[1], 1);
        libc::dup2(fds[1], 2);
        libc::close(fds[1]);
    }
    // SAFETY: fds[0] is the read end we just made and own from here on.
    let read = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    std::thread::Builder::new()
        .name("olink-log".into())
        .spawn(move || {
            for line in std::io::BufReader::new(read).lines() {
                match line {
                    Ok(l) => write(&l),
                    Err(_) => break,
                }
            }
        })
        .ok();
}
