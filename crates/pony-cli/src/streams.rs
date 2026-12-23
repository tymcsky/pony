//! Keeps Pony's own input and output away from the programs that outlive it.

/// The background process and the servers of local models go on when a command ends. On Windows a
/// program that starts another one hands it every handle that can be inherited, also when the new
/// program gets other streams. Whoever reads the output of a command, such as a pipe, would then
/// wait until those programs end too.
///
/// A program that is meant to use these streams still can: the standard library gives it copies.
#[cfg(windows)]
pub fn keep_to_this_process() {
    use std::{
        io::{stderr, stdin, stdout},
        os::windows::io::AsRawHandle,
    };
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    let handles = [
        stdin().as_raw_handle(),
        stdout().as_raw_handle(),
        stderr().as_raw_handle(),
    ];
    for handle in handles {
        // It fails if Pony was started without this stream, and then there is nothing to keep.
        // SAFETY: the call only changes a flag of a handle that is open as long as Pony runs.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Elsewhere a new program gets only the streams that are meant for it.
#[cfg(not(windows))]
pub fn keep_to_this_process() {}
