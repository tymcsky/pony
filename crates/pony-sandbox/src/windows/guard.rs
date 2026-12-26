//! Protects the helper that starts a command.
//!
//! The helper runs as the user of the project, without the restrictions that it gives the command.
//! The command has the same user, so without this it could take the helper over and get rid of them.
//!
//! A command that already runs could still reach the helper of the next one in the moment before it
//! is closed. It would then have what any Windows user has, but no other project and no network.

use std::{io, ptr::null_mut};

use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE},
    Security::{
        DACL_SECURITY_INFORMATION, SetKernelObjectSecurity, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_DEFAULT_DACL, TokenDefaultDacl,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        Threading::{GetCurrentProcess, OpenProcessToken, OpenThread, THREAD_WRITE_DAC},
    },
};

use super::{Handle, Local, check, descriptor, list};

/// Only for Windows itself. The entry for owners takes away what Windows gives them otherwise: the
/// right to change the entries.
const CLOSED: &str = "D:(A;;GA;;;SY)(A;;RC;;;OW)";

/// Closes a new process of the sandbox user, before it runs.
pub fn close(process: &Handle) -> io::Result<()> {
    set(process, &descriptor(CLOSED)?)
}

fn set(object: &Handle, closed: &Local) -> io::Result<()> {
    // SAFETY: the handle is open, and the descriptor is valid while `Local` lives.
    check(unsafe { SetKernelObjectSecurity(object.0, DACL_SECURITY_INFORMATION, closed.0) })
}

/// Closes the threads of this process, and the ones that Windows adds to it later.
pub fn close_threads() -> io::Result<()> {
    let closed = descriptor(CLOSED)?;
    // SAFETY: `Handle` closes what the calls open. `default` and the list in it live until the
    // call returns, and `entry` says how large it is.
    unsafe {
        let mut token = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_DEFAULT,
            &mut token,
        ))?;
        let token = Handle(token);
        let default = TOKEN_DEFAULT_DACL {
            DefaultDacl: list(&closed)?,
        };
        check(SetTokenInformation(
            token.0,
            TokenDefaultDacl,
            (&raw const default).cast(),
            size_of_val(&default) as u32,
        ))?;

        let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if threads == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let threads = Handle(threads);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(threads.0, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == std::process::id() {
                close_thread(entry.th32ThreadID, &closed)?;
            }
            more = Thread32Next(threads.0, &mut entry);
        }
    }
    Ok(())
}

fn close_thread(id: u32, closed: &Local) -> io::Result<()> {
    // SAFETY: `Handle` closes the thread.
    let thread = unsafe { OpenThread(THREAD_WRITE_DAC, 0, id) };
    if thread.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error().map(|code| code as u32) {
            // It ended since the list was made.
            Some(ERROR_INVALID_PARAMETER) => Ok(()),
            // Windows added it after the default changed, so it is closed already. The owner of any
            // other thread can always open it for this.
            Some(ERROR_ACCESS_DENIED) => Ok(()),
            _ => Err(error),
        };
    }
    set(&Handle(thread), closed)
}
