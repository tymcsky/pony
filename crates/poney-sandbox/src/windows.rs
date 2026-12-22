//! The sandbox for Windows, which needs no administrator.
//!
//! Commands run with a restricted token. Windows then allows something only if the user may do it
//! and one of a few extra identities may do it too. One of these identities is made up for the
//! project, and only the project and the temporary folder grant it anything. The method is close
//! to OpenAI's description of the first Codex sandbox:
//! <https://openai.com/index/building-codex-windows-sandbox/>.
//!
//! Unlike there, the token is not a write-restricted one. For such a token, Windows does not count
//! deleting a file and changing its permissions as writing, so a command could still do both
//! everywhere. The price is that reading is limited too: in the user's own folder, a command can
//! only read the project and the places where development tools are installed. These grant that to
//! a second identity, which all projects share.
//!
//! Such a token has to be made in the process that starts the command, so Poney starts itself with
//! [`HELPER`] first.

use std::{
    env,
    ffi::{OsStr, OsString, c_void},
    fs, io,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
};

use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, HANDLE_FLAG_INHERIT, LocalFree,
            SetHandleInformation,
        },
        Security::{
            ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                ConvertStringSidToSidW, DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS,
                GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW,
                SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
            },
            CONTAINER_INHERIT_ACE, CreateRestrictedToken, DACL_SECURITY_INFORMATION,
            DISABLE_MAX_PRIVILEGE, EqualSid, GetAce, GetSecurityDescriptorDacl,
            GetTokenInformation, INHERITED_ACE, InitializeSecurityDescriptor, LUA_TOKEN,
            NO_INHERITANCE, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID,
            SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED, SECURITY_ATTRIBUTES,
            SECURITY_DESCRIPTOR, SID_AND_ATTRIBUTES, SetFileSecurityW,
            SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetTokenInformation,
            TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE,
            TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenDefaultDacl,
            TokenGroups, TokenUser,
        },
        Storage::FileSystem::{
            DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
            FILE_GENERIC_WRITE, FILE_READ_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
            FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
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
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
                CreateProcessAsUserW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                GetCurrentProcess, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
                OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
                ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
                UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::PWSTR,
};

use crate::{HELPER, Options};

pub const BLOCKS_NETWORK: bool = false;

/// Everything but changing permissions and deleting what belongs to others.
const PROJECT_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE;
const ANY_CHANGE: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER;
const READ_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// What everyone may do, and all users of the computer, and restricted programs. This covers
/// Windows itself and installed programs, but not the user's own folder.
const COMMON: [&str; 3] = ["S-1-1-0", "S-1-5-32-545", "S-1-5-12"];
/// Where development tools are, in the user's folder. Folders in `PATH` are added to these.
const TOOLS: [&str; 16] = [
    ".cargo",
    ".rustup",
    ".gitconfig",
    ".config/git",
    ".dotnet",
    ".nuget",
    ".bun",
    ".deno",
    "go",
    "scoop",
    "AppData/Local/Programs",
    "AppData/Local/pnpm",
    "AppData/Local/uv",
    "AppData/Roaming/npm",
    "AppData/Roaming/nvm",
    "AppData/Roaming/uv",
];
/// Files in these places that hold keys.
const KEYS: [&str; 2] = [".cargo/credentials.toml", ".cargo/credentials"];
/// Marks the group that stands for the logon session.
const LOGON_ID: u32 = 0xC000_0000;

#[derive(Debug)]
pub struct System {
    /// Poney itself.
    program: PathBuf,
    identity: String,
    /// The user's own folder.
    profile: Option<PathBuf>,
}

impl System {
    pub fn new(options: &Options, _: &Path) -> Result<Self, String> {
        let profile = env::var_os("USERPROFILE").map(PathBuf::from);
        let profile = profile.and_then(|path| plain(&path));
        Ok(System {
            program: env::current_exe().map_err(|error| error.to_string())?,
            identity: identity(&options.root),
            profile,
        })
    }

    pub fn prepare(&self, options: &Options, temp: &Path, protected: &[PathBuf]) -> io::Result<()> {
        let sid = Sid::parse(&self.identity)?;
        let reader = Sid::parse(&reader())?;
        for path in options.write.iter().chain([&options.root]) {
            open(&sid, &self.identity, path, PROJECT_ACCESS, &options.home)?;
        }
        for path in options.read.iter().cloned().chain(self.tools()) {
            // Some of these may belong to someone else. Then they stay closed.
            let _ = open(&reader, "read", &path, READ_ACCESS, &options.home);
        }
        if let Some(profile) = &self.profile {
            for key in KEYS.map(|name| profile.join(name)) {
                if key.exists() && !has_entry(&key, &reader, true)? {
                    change(&key, entry(&reader, FILE_READ_DATA, true, false))?;
                }
            }
            // Many programs look at each folder on the way to a file.
            for path in options
                .write
                .iter()
                .chain([&options.root])
                .map(PathBuf::as_path)
                .chain([temp])
            {
                let above = path.ancestors().skip(1);
                for folder in above.take_while(|folder| folder.starts_with(profile)) {
                    if !has_entry(folder, &reader, false)? {
                        change_only(folder, entry(&reader, READ_ACCESS, false, false))?;
                    }
                }
            }
        }
        if !has_entry(temp, &sid, false)? {
            change(temp, entry(&sid, PROJECT_ACCESS, false, true))?;
        }
        for path in protected {
            if !has_entry(path, &sid, true)? {
                change(path, entry(&sid, ANY_CHANGE, true, path.is_dir()))?;
            }
        }
        // Moving the folder away would also move what is protected in it.
        let git = options.root.join(".git");
        if git.is_dir() && !has_entry(&git, &sid, true)? {
            let entry = entry(&sid, DELETE | WRITE_DAC | WRITE_OWNER, true, false);
            change(&git, entry)?;
        }
        Ok(())
    }

    /// The places in the user's folder where tools are installed.
    fn tools(&self) -> Vec<PathBuf> {
        let Some(profile) = &self.profile else {
            return Vec::new();
        };
        let mut paths: Vec<_> = TOOLS.iter().map(|name| profile.join(name)).collect();
        paths.retain(|path| path.exists());
        let path = env::var_os("PATH").unwrap_or_default();
        let own = [
            PathBuf::new(),
            "AppData".into(),
            "AppData/Local".into(),
            "AppData/Roaming".into(),
        ];
        for folder in env::split_paths(&path).filter_map(|folder| plain(&folder)) {
            let inside = folder.starts_with(profile) && folder.is_dir();
            // Such an entry would open much more than tools.
            let wide = own.iter().any(|name| folder == profile.join(name));
            if inside && !wide && !paths.iter().any(|known| folder.starts_with(known)) {
                paths.push(folder);
            }
        }
        paths
    }

    pub fn command(&self, _: &Options, _: &Path, _: &[PathBuf]) -> Command {
        let mut command = Command::new(&self.program);
        command.arg(HELPER).arg(&self.identity);
        command
    }
}

pub fn temp_inside(temp: &Path) -> &Path {
    temp
}

/// Resolves links, without the prefix that Windows adds.
fn plain(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    let text = path.to_str()?;
    Some(text.strip_prefix(r"\\?\").unwrap_or(text).into())
}

/// Lets an identity use a folder. Windows copies the entry to every file in it, which can take a
/// while, so a note says when that was finished.
fn open(sid: &Sid, name: &str, folder: &Path, access: u32, home: &Path) -> io::Result<()> {
    let notes = home.join("sandbox");
    let note = notes.join(format!("{name}-{}", identity(folder)));
    if note.exists() && has_entry(folder, sid, false)? {
        return Ok(());
    }
    change(folder, entry(sid, access, false, folder.is_dir()))?;
    fs::create_dir_all(&notes)?;
    fs::write(note, folder.to_string_lossy().as_bytes())
}

/// The identity that may read development tools.
fn reader() -> String {
    identity(Path::new("tools for all projects"))
}

/// An identity for a folder. It is the same each time, because the folder's permissions name it.
fn identity(folder: &Path) -> String {
    let text = folder.to_string_lossy().to_lowercase();
    // FNV-1a with 128 bits.
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    for byte in text.bytes() {
        hash = (hash ^ u128::from(byte)).wrapping_mul((1 << 88) + 0x13b);
    }
    let part = |shift: u32| (hash >> shift) as u32;
    let (a, b, c, d) = (part(96), part(64), part(32), part(0));
    format!("S-1-5-21-{a}-{b}-{c}-{d}")
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Turns the result of a Windows function into an error if it is zero.
fn check(result: i32) -> io::Result<()> {
    match result {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn check_code(code: u32) -> io::Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Memory that Windows allocated.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a function whose result is freed with `LocalFree`, or it
        // is null, which is allowed.
        unsafe { LocalFree(self.0) };
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed only here.
        unsafe { CloseHandle(self.0) };
    }
}

struct Sid(Local);

impl Sid {
    fn parse(text: &str) -> io::Result<Self> {
        let mut sid = null_mut();
        // SAFETY: the text ends with a zero, and `sid` receives memory that `Local` frees.
        check(unsafe { ConvertStringSidToSidW(wide(text).as_ptr(), &mut sid) })?;
        Ok(Sid(Local(sid)))
    }

    fn get(&self) -> PSID {
        self.0.0
    }
}

/// The permissions of a file, and the memory that holds them.
fn permissions(path: &Path) -> io::Result<(*mut ACL, Local)> {
    let (mut list, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the path ends with a zero, and the results are only used while `Local` lives.
    check_code(unsafe {
        GetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        )
    })?;
    Ok((list, Local(descriptor)))
}

/// Whether the file itself, not a folder above it, has an entry for the identity.
fn has_entry(path: &Path, sid: &Sid, deny: bool) -> io::Result<bool> {
    let (list, _memory) = permissions(path)?;
    if list.is_null() {
        return Ok(false);
    }
    // SAFETY: `list` is valid while `_memory` lives, and `GetAce` checks the index. Both kinds of
    // entries that are looked at have the same layout.
    unsafe {
        for index in 0..u32::from((*list).AceCount) {
            let mut ace = null_mut();
            check(GetAce(list, index, &mut ace))?;
            let header = *ace.cast::<ACE_HEADER>();
            const { assert!(size_of::<ACCESS_ALLOWED_ACE>() == size_of::<ACCESS_DENIED_ACE>()) };
            let own = u32::from(header.AceFlags) & INHERITED_ACE == 0;
            if own && header.AceType == u8::from(deny) {
                let start = &raw const (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart;
                if EqualSid(start.cast_mut().cast(), sid.get()) != 0 {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn entry(sid: &Sid, access: u32, deny: bool, inherit: bool) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: if deny { DENY_ACCESS } else { GRANT_ACCESS },
        grfInheritance: match inherit {
            true => CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            false => NO_INHERITANCE,
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.get().cast(),
        },
    }
}

/// Adds an entry to a folder without looking at what is in it, which would take very long for the
/// user's whole folder.
fn change_only(path: &Path, entry: EXPLICIT_ACCESS_W) -> io::Result<()> {
    let (list, _memory) = permissions(path)?;
    let mut new = null_mut();
    // SAFETY: the entry's identity and `list` are alive, `Local` frees the new list, and
    // `descriptor` is initialized before it is used.
    unsafe {
        check_code(SetEntriesInAclW(1, &entry, list, &mut new))?;
        let new = Local(new.cast());
        let mut descriptor: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let start: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
        check(InitializeSecurityDescriptor(start, 1))?;
        check(SetSecurityDescriptorDacl(start, 1, new.0.cast(), 0))?;
        // Keep saying that the other entries come from the folder above.
        let inherited = SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        check(SetSecurityDescriptorControl(start, inherited, inherited))?;
        check(SetFileSecurityW(
            wide(path).as_ptr(),
            DACL_SECURITY_INFORMATION,
            start,
        ))
    }
}

/// Changes the permissions of a file, or of a folder and everything in it.
fn change(path: &Path, entry: EXPLICIT_ACCESS_W) -> io::Result<()> {
    let (list, _memory) = permissions(path)?;
    let mut new = null_mut();
    // SAFETY: the entry's identity and `list` are alive, and `Local` frees the new list.
    unsafe {
        check_code(SetEntriesInAclW(1, &entry, list, &mut new))?;
        let new = Local(new.cast());
        check_code(SetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new.0.cast(),
            null(),
        ))
    }
}

/// Runs a command with a restricted token, and waits for it.
pub fn run_helper(mut args: impl Iterator<Item = OsString>) -> io::Result<i32> {
    let missing = || io::Error::new(io::ErrorKind::InvalidInput, "no command");
    let identity = args.next().ok_or_else(missing)?;
    let identity = identity.to_string_lossy().into_owned();
    let mut line = command_line(args);
    if line.is_empty() {
        return Err(missing());
    }
    line.push(0);

    let token = token(&identity)?;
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
        // The command gets a console of its own. In Poney's, it could answer Poney's questions.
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
fn command_line(args: impl Iterator<Item = OsString>) -> Vec<u16> {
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

fn token(identity: &str) -> io::Result<Token> {
    let mut own = null_mut();
    let access = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT;
    // SAFETY: `own` receives a handle that `Handle` closes.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut own) })?;
    let own = Handle(own);

    let groups = information(&own, TokenGroups)?;
    let user = information(&own, TokenUser)?;
    let mut allowed = vec![identity.to_owned()];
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

    let mut rules = format!("D:(A;;GA;;;SY)(A;;GA;;;{user})");
    for sid in &allowed {
        rules.push_str(&format!("(A;;GA;;;{sid})"));
    }
    allowed.extend(COMMON.map(String::from));
    allowed.push(reader());
    let mut descriptor = null_mut();
    // SAFETY: the text ends with a zero, and `Local` frees the result.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(rules).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let descriptor = Local(descriptor);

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
    // new token. `list` points into `descriptor`.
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
        let (mut present, mut list, mut defaulted) = (0, null_mut(), 0);
        check(GetSecurityDescriptorDacl(
            descriptor.0,
            &mut present,
            &mut list,
            &mut defaulted,
        ))?;
        let default = TOKEN_DEFAULT_DACL { DefaultDacl: list };
        check(SetTokenInformation(
            handle.0,
            TokenDefaultDacl,
            (&raw const default).cast(),
            size_of_val(&default) as u32,
        ))?;
        Ok(Token { handle, descriptor })
    }
}

/// The memory is made of `u64`, so that it is aligned for the structures in it.
fn information(token: &Handle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    let mut len = 0;
    // SAFETY: the first call only asks for the length, and the second one gets that much memory.
    unsafe {
        GetTokenInformation(token.0, class, null_mut(), 0, &mut len);
        let mut memory = vec![0_u64; (len as usize).div_ceil(8)];
        let start = memory.as_mut_ptr().cast();
        check(GetTokenInformation(token.0, class, start, len, &mut len))?;
        Ok(memory)
    }
}

/// # Safety
/// `sid` must point to a valid identity.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text: PWSTR = null_mut();
    // SAFETY: the caller vouches for `sid`. The text ends with a zero, and `Local` frees it.
    unsafe {
        check(ConvertSidToStringSidW(sid, &mut text))?;
        let _memory = Local(text.cast());
        let len = (0..).take_while(|&at| *text.add(at) != 0).count();
        let units = std::slice::from_raw_parts(text, len);
        Ok(String::from_utf16_lossy(units))
    }
}

/// A desktop without a screen. From the user's desktop, a command could type into other windows.
struct Desktop {
    handle: HDESK,
    name: Vec<u16>,
}

impl Desktop {
    fn new(descriptor: &Local) -> io::Result<Self> {
        let name = wide(format!("poney-{}", std::process::id()));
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

/// A job that ends all its processes when Poney's helper ends, and keeps them from the clipboard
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

fn standard_handles() -> io::Result<[HANDLE; 3]> {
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

    #[test]
    fn each_folder_has_its_own_identity() {
        let a = identity(Path::new(r"C:\a"));
        assert_eq!(a, identity(Path::new(r"c:\A")));
        assert_ne!(a, identity(Path::new(r"C:\b")));
        assert!(Sid::parse(&a).is_ok());
    }
}
