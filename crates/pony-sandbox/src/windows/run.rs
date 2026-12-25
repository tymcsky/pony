//! Starts a command with a restricted token, on a desktop and in a job of its own.

use std::{
    env,
    ffi::OsString,
    io,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::PathBuf,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{GENERIC_ALL, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation},
    Security::{
        CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, LUA_TOKEN, PSECURITY_DESCRIPTOR,
        SECURITY_ATTRIBUTES, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_QUERY,
        TOKEN_USER, TokenDefaultDacl, TokenGroups, TokenUser,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
            JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS,
            JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
            JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        StationsAndDesktops::{CloseDesktop, CreateDesktopW, HDESK},
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, OpenProcessToken,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};

use super::{
    COMMON, DATA, Handle, KEPT, Local, OWN, Sid, account, check, descriptor, identity, information,
    list, missing, reader, sid_text, wide,
};

/// Marks the group that stands for the logon session.
const LOGON_ID: u32 = 0xC000_0000;

/// Runs a command with a restricted token, and waits for it. `alone` says that the user of this process
/// belongs to the project.
pub fn run_restricted(
    identity: &str,
    alone: bool,
    args: impl Iterator<Item = OsString>,
) -> io::Result<i32> {
    let mut line = command_line(args);
    if let Some(command) = env::var_os(account::COMMAND) {
        // SAFETY: this process has no other threads.
        unsafe { env::remove_var(account::COMMAND) };
        line = command.encode_wide().collect();
    }
    if line.is_empty() {
        return Err(missing());
    }
    line.push(0);
    let own = env::var_os(OWN).map(PathBuf::from);
    if let Some(own) = &own {
        // SAFETY: this process has no other threads.
        unsafe {
            env::remove_var(OWN);
            for (variable, name) in DATA {
                env::set_var(variable, own.join("data").join(name));
            }
        }
    }

    let kept = env::var_os(KEPT).map(PathBuf::from);
    // SAFETY: this process has no other threads.
    unsafe { env::remove_var(KEPT) };

    let shared: Vec<_> = [&own, &kept].into_iter().flatten().collect();
    let token = token(identity, alone, &shared)?;
    let desktop = Desktop::new(&token.descriptor)?;
    let job = job()?;
    let handles = standard_handles()?;
    let mut attributes = Attributes::new(&handles)?;

    // SAFETY: zero is valid for these structures. Everything they point to lives until the process
    // was created.
    unsafe {
        let mut startup: STARTUPINFOEXW = std::mem::zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.lpDesktop = desktop.name.as_ptr().cast_mut();
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attributes.memory.as_mut_ptr().cast();
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        // The command gets a console of its own. In Pony's, it could answer Pony's questions.
        check(CreateProcessAsUserW(
            token.handle.0,
            null(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            null(),
            null(),
            &startup.StartupInfo,
            &mut process,
        ))?;
        let (child, main) = (Handle(process.hProcess), Handle(process.hThread));
        if AssignProcessToJobObject(job.0, child.0) == 0 {
            let error = io::Error::last_os_error();
            TerminateProcess(child.0, 1);
            return Err(error);
        }
        ResumeThread(main.0);
        WaitForSingleObject(child.0, INFINITE);
        let mut code = 0;
        check(GetExitCodeProcess(child.0, &mut code))?;
        Ok(code as i32)
    }
}

/// Joins arguments the way that Windows programs take them apart again.
pub fn command_line(args: impl Iterator<Item = OsString>) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for arg in args {
        if !line.is_empty() {
            line.push(b' '.into());
        }
        line.push(QUOTE);
        let mut backslashes = 0;
        for unit in arg.encode_wide() {
            match unit {
                BACKSLASH => backslashes += 1,
                _ => {
                    if unit == QUOTE {
                        line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                    }
                    backslashes = 0;
                }
            }
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
        line.push(QUOTE);
    }
    line
}

struct Token {
    handle: Handle,
    /// Who may use what the command creates, such as pipes and processes.
    descriptor: Local,
}

fn token(project: &str, alone: bool, shared: &[&PathBuf]) -> io::Result<Token> {
    let mut own = null_mut();
    let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
    // SAFETY: `own` receives a handle that `Handle` closes.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) })?;
    let own = Handle(own);

    let groups = information(&own, TokenGroups)?;
    let user = information(&own, TokenUser)?;
    let mut allowed = vec![project.to_owned()];
    // SAFETY: Windows filled the memory with these structures, which it aligned for them.
    let user = unsafe {
        let groups = groups.as_ptr().cast::<TOKEN_GROUPS>();
        let first = (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>();
        for group in std::slice::from_raw_parts(first, (*groups).GroupCount as usize) {
            if group.Attributes & LOGON_ID == LOGON_ID {
                allowed.push(sid_text(group.Sid)?);
            }
        }
        sid_text((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)?
    };

    // The logon session is not named here. Windows gives the sandbox users the one of the person too,
    // so a command could then take over the programs of other projects.
    let rules = format!("D:(A;;GA;;;SY)(A;;GA;;;{user})(A;;GA;;;{project})");
    if alone {
        // Lets the programs of a command use each other's pipes, see [`pool`].
        allowed.push(user);
    }
    allowed.extend(COMMON.map(String::from));
    allowed.push(reader());
    allowed.extend(shared.iter().map(|folder| identity(folder)));
    let descriptor = descriptor(&rules)?;

    let sids = allowed.iter().map(|text| Sid::parse(text));
    let sids = sids.collect::<io::Result<Vec<_>>>()?;
    let restrict: Vec<_> = sids
        .iter()
        .map(|sid| SID_AND_ATTRIBUTES {
            Sid: sid.get(),
            Attributes: 0,
        })
        .collect();
    let mut restricted = null_mut();
    // SAFETY: `restrict` and the identities it points to live long enough, and `Handle` closes the
    // new token. The list in `default` points into `descriptor`.
    unsafe {
        check(CreateRestrictedToken(
            own.0,
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            0,
            null(),
            0,
            null(),
            restrict.len() as u32,
            restrict.as_ptr(),
            &mut restricted,
        ))?;
        let handle = Handle(restricted);
        let default = TOKEN_DEFAULT_DACL {
            DefaultDacl: list(&descriptor)?,
        };
        check(SetTokenInformation(
            handle.0,
            TokenDefaultDacl,
            (&raw const default).cast(),
            size_of_val(&default) as u32,
        ))?;
        Ok(Token { handle, descriptor })
    }
}

/// A desktop without a screen. From the user's desktop, a command could type into other windows.
struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
}

impl Desktop {
    fn new(descriptor: &Local) -> io::Result<Self> {
        let name = wide(format!("pony-{}", std::process::id()));
        let descriptor: PSECURITY_DESCRIPTOR = descriptor.0;
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: the name ends with a zero, and `security` lives until the call returns.
        let handle =
            unsafe { CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, &security) };
        match handle.is_null() {
            true => Err(io::Error::last_os_error()),
            false => Ok(Desktop { handle, name }),
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed only here.
        unsafe { CloseDesktop(self.handle) };
    }
}

/// A job that ends all its processes when Pony's helper ends, and keeps them from the clipboard
/// and from other windows.
fn job() -> io::Result<Handle> {
    // SAFETY: the structures live until each call returns, and `Handle` closes the job.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ))?;
        let screen = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        check(SetInformationJobObject(
            job.0,
            JobObjectBasicUIRestrictions,
            (&raw const screen).cast(),
            size_of_val(&screen) as u32,
        ))?;
        Ok(job)
    }
}

pub fn standard_handles() -> io::Result<[HANDLE; 3]> {
    let handles = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        // SAFETY: the handles stay open as long as this process runs.
        check(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    }
    Ok(handles)
}

/// Says that the command inherits only its standard handles.
struct Attributes {
    memory: Vec<u64>,
    /// The list points here.
    _handles: Box<[HANDLE]>,
}

impl Attributes {
    fn new(handles: &[HANDLE; 3]) -> io::Result<Self> {
        // Windows refuses a handle that is listed twice.
        let mut unique: Vec<HANDLE> = Vec::new();
        for handle in handles {
            if !unique.contains(handle) {
                unique.push(*handle);
            }
        }
        let unique = unique.into_boxed_slice();
        let mut size = 0;
        // SAFETY: the first call only asks for the size. The box keeps the handles in place for as
        // long as the list exists.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
            let mut memory = vec![0_u64; size.div_ceil(8)];
            let list = memory.as_mut_ptr().cast();
            check(InitializeProcThreadAttributeList(list, 1, 0, &mut size))?;
            let attributes = Attributes {
                memory,
                _handles: unique,
            };
            check(UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                attributes._handles.as_ptr().cast(),
                size_of_val(&*attributes._handles),
                null_mut(),
                null(),
            ))?;
            Ok(attributes)
        }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: `new` initialized the list.
        unsafe { DeleteProcThreadAttributeList(self.memory.as_mut_ptr().cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted() {
        let line = |args: &[&str]| {
            String::from_utf16(&command_line(args.iter().map(OsString::from))).unwrap()
        };
        assert_eq!(line(&["a", "b c", ""]), r#""a" "b c" """#);
        assert_eq!(line(&[r#"say "x\""#, r"c:\"]), r#""say \"x\\\"" "c:\\""#);
    }
}
