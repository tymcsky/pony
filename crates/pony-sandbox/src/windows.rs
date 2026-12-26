//! The sandbox for Windows.
//!
//! Limiting files needs no administrator. Blocking the network does, once: `pony sandbox --setup`
//! adds Windows users and firewall rules for them. From then on, commands run as one of these users,
//! see [`account`]. Each project has a user of its own, see [`pool`].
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
//! The temporary folder has a third identity, because all copies of a project share it. Next to it
//! is a folder that commands get as `APPDATA` and `LOCALAPPDATA`, since many programs do not even
//! start if they cannot save their settings there. The tools that are installed in the real folders
//! are linked in it. The folder for downloaded tools has an identity of its own for the same reason.
//!
//! Such a token has to be made in the process that starts the command, so Pony starts itself with
//! [`HELPER`] first.

use std::{
    env,
    ffi::{OsStr, OsString, c_void},
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree},
        Security::{
            ACL,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                ConvertStringSidToSidW, EXPLICIT_ACCESS_W, REVOKE_ACCESS, SDDL_REVISION_1,
            },
            GetSecurityDescriptorDacl, GetTokenInformation, PSID, TOKEN_INFORMATION_CLASS,
        },
        Storage::FileSystem::{
            DELETE, FILE_ALL_ACCESS, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE,
            FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_DATA, FILE_WRITE_ATTRIBUTES,
            FILE_WRITE_DATA, FILE_WRITE_EA, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
        },
    },
    core::PWSTR,
};

use crate::{HELPER, Options, paths, proxy::Proxy};

#[path = "windows/access.rs"]
mod access;
#[path = "windows/account.rs"]
mod account;
#[path = "windows/admin.rs"]
mod admin;
#[path = "windows/filters.rs"]
mod filters;
#[path = "windows/guard.rs"]
mod guard;
#[path = "windows/pool.rs"]
mod pool;
#[path = "windows/run.rs"]
mod run;

use access::{change, change_only, entries, entry, has_entries, has_entry};
use account::{Account, Accounts};
use run::{command_line, run_restricted, standard_handles};

pub use admin::{change as change_setup, describe as describe_setup};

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
/// Tells the helper where the folders are that commands have for themselves.
const OWN: &str = "PONY_SANDBOX_OWN";
/// Tells the helper where the folder for downloaded tools is.
const KEPT: &str = "PONY_SANDBOX_TOOLS";
/// The folders in `AppData` that programs use, and the variables that name them.
const DATA: [(&str, &str); 2] = [("LOCALAPPDATA", "Local"), ("APPDATA", "Roaming")];
/// Tells the helper that the user it runs as belongs to this project alone.
const ALONE: &str = "--alone";
/// Stands for whoever owns a file. Without an entry for it, owners may always change the permissions.
const OWNER: &str = "S-1-3-4";

/// The Windows user that the commands of a project run as.
#[derive(Debug)]
struct User {
    account: Account,
    /// Gets access to what projects share. It is the group of all sandbox users, or the user itself
    /// after an older setup.
    everyone: String,
    /// Why the project shares the user with others. `None` if it does not.
    shared: Option<String>,
}

#[derive(Debug)]
pub struct System {
    /// Pony itself.
    program: PathBuf,
    identity: String,
    /// The user's own folder.
    profile: Option<PathBuf>,
    /// The user that commands run as, or why they can use the network.
    account: Result<User, String>,
    /// The way to the hosts that commands may reach.
    proxy: Option<Proxy>,
}

impl System {
    pub fn new(options: &Options, temp: &Path) -> Result<Self, String> {
        let profile = env::var_os("USERPROFILE").map(PathBuf::from);
        let profile = profile.and_then(|path| plain(&path));
        let program = env::current_exe().map_err(|error| error.to_string())?;
        let identity = identity(&options.root);
        let account = match options.network {
            true => Err("the settings allow it".into()),
            false => find_account(&program, &identity, options),
        };
        let proxy = match account.is_ok() && !options.hosts.is_empty() {
            true => {
                let proxy = Proxy::start(&options.hosts, filters::FIRST_DYNAMIC_PORT);
                Some(proxy.map_err(|error| format!("cannot start the proxy: {error}"))?)
            }
            false => None,
        };
        let system = System {
            program,
            identity,
            profile,
            account,
            proxy,
        };
        let opened = system.open_own(own(temp));
        opened.map_err(|error| format!("cannot open the temporary folder: {error}"))?;
        Ok(system)
    }

    /// Lets commands use the folders of the session, and gets the one for the data of programs
    /// ready. This happens only while the folders are empty. Later, a command could have put links
    /// to other places there, which would then be opened as well.
    fn open_own(&self, own: &Path) -> io::Result<()> {
        let sid = Sid::parse(&identity(own))?;
        let everyone = self.everyone()?;
        let sids: Vec<_> = [&sid].into_iter().chain(&everyone).collect();
        let data = own.join("data");
        if data.exists() {
            return match has_entries(own, &sids)? {
                true => Ok(()),
                false => Err(io::Error::other(
                    "the setup of the sandbox has changed. Start Pony again",
                )),
            };
        }
        change(own, &entries(&sids, PROJECT_ACCESS, true))?;
        for (_, name) in DATA {
            fs::create_dir_all(data.join(name))?;
        }
        let Some(profile) = &self.profile else {
            return Ok(());
        };
        // A folder comes before the ones in it.
        let mut tools = self.tools();
        tools.sort();
        for tool in tools.iter().filter(|tool| tool.is_dir()) {
            for (_, name) in DATA {
                let Ok(rest) = tool.strip_prefix(profile.join("AppData").join(name)) else {
                    continue;
                };
                let link = data.join(name).join(rest);
                if let Some(folder) = link.parent().filter(|_| !link.exists()) {
                    // Without the link, only this tool is missing.
                    let _ = fs::create_dir_all(folder);
                    let _ = junction::create(tool, &link);
                }
            }
        }
        Ok(())
    }

    /// The identity of the user that commands run as, if it is not the person.
    fn user(&self) -> io::Result<Option<Sid>> {
        let user = self.account.as_ref().ok();
        user.map(|user| Sid::parse(&user.account.sid)).transpose()
    }

    /// The identity that all sandbox users have, for what projects share.
    fn everyone(&self) -> io::Result<Option<Sid>> {
        let user = self.account.as_ref().ok();
        user.map(|user| Sid::parse(&user.everyone)).transpose()
    }

    /// Whether the commands run as a user that no other project has.
    fn is_alone(&self) -> bool {
        self.account
            .as_ref()
            .is_ok_and(|user| user.shared.is_none())
    }

    pub fn pipes(&self) -> Result<(), &str> {
        match &self.account {
            Ok(user) => user.shared.as_deref().map_or(Ok(()), Err),
            Err(reason) => Err(reason),
        }
    }

    pub fn closed_path(&self, options: &Options, temp: &Path, text: &str) -> Option<String> {
        let mut open = self.tools();
        open.extend([options.root.clone(), own(temp).to_owned()]);
        let more = options.write.iter().chain(&options.read);
        open.extend(more.chain(&options.tools).cloned());
        let open = open.iter().map(|path| path.to_string_lossy().into_owned());
        let profile = self.profile.as_ref()?.to_str()?;
        paths::closed(text, profile, &open.collect::<Vec<_>>())
    }

    pub fn network(&self) -> Result<(), &str> {
        self.account.as_ref().map(|_| ()).map_err(String::as_str)
    }

    pub fn prepare(&self, options: &Options, temp: &Path, protected: &[PathBuf]) -> io::Result<()> {
        let sid = Sid::parse(&self.identity)?;
        let reader = Sid::parse(&reader())?;
        // Windows asks twice: once for the user, and once for the identities that restrict it.
        let (user, everyone) = (self.user()?, self.everyone()?);
        let project: Vec<_> = [&sid].into_iter().chain(&user).collect();
        let readers: Vec<_> = [&reader].into_iter().chain(&everyone).collect();
        for path in options.write.iter().chain([&options.root]) {
            open(
                &project,
                &self.identity,
                path,
                PROJECT_ACCESS,
                &options.home,
            )?;
        }
        if let Some(tools) = &options.tools {
            let kept = Sid::parse(&identity(tools))?;
            let sids: Vec<_> = [&kept].into_iter().chain(&everyone).collect();
            open(&sids, "tools", tools, PROJECT_ACCESS, &options.home)?;
            let owner = Sid::parse(OWNER)?;
            if self.is_alone() && !has_entry(tools, &owner, false)? {
                // The folder outlives a copy of the project, and another project may get the user
                // of the copy.
                change(tools, &[entry(&owner, READ_CONTROL, false, true)])?;
            }
        }
        for path in options.read.iter().cloned().chain(self.tools()) {
            // Some of these may belong to someone else. Then they stay closed.
            let _ = open(&readers, "read", &path, READ_ACCESS, &options.home);
        }
        if let Some(profile) = &self.profile {
            for key in KEYS.map(|name| profile.join(name)) {
                if key.exists() && !has_entry(&key, &reader, true)? {
                    change(&key, &[entry(&reader, FILE_READ_DATA, true, false)])?;
                }
            }
            // Many programs look at each folder on the way to a file.
            for path in options
                .write
                .iter()
                .chain([&options.root])
                .map(PathBuf::as_path)
                .chain([own(temp)])
                .chain(options.tools.as_deref())
            {
                let above = path.ancestors().skip(1);
                for folder in above.take_while(|folder| folder.starts_with(profile)) {
                    if !has_entries(folder, &readers)? {
                        change_only(folder, &entries(&readers, READ_ACCESS, false))?;
                    }
                }
            }
        }
        for path in protected {
            self.protect(path, &sid, ANY_CHANGE, path.is_dir())?;
        }
        // Moving the folder away would also move what is protected in it.
        let git = options.root.join(".git");
        if git.is_dir() {
            self.protect(&git, &sid, DELETE | WRITE_DAC | WRITE_OWNER, false)?;
        }
        Ok(())
    }

    /// Denies a project's commands some access to a file or folder that they can use otherwise.
    fn protect(&self, path: &Path, project: &Sid, access: u32, inherit: bool) -> io::Result<()> {
        let owner = Sid::parse(OWNER)?;
        let mut new = Vec::new();
        if !has_entry(path, project, true)? {
            new.push(entry(project, access, true, inherit));
        }
        if self.is_alone() && !has_entry(path, &owner, false)? {
            // A command may own it. As an owner it could change the permissions in spite of the
            // entry above, unless there is an entry for owners. This one takes nothing away from
            // the person.
            new.push(entry(&owner, FILE_ALL_ACCESS, false, inherit));
        }
        match new.is_empty() {
            true => Ok(()),
            false => change(path, &new),
        }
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

    pub fn command(&self, options: &Options, temp: &Path, _: &[PathBuf]) -> Command {
        let mut command = Command::new(&self.program);
        // The helper itself still needs the real folders, for the password of the sandbox user.
        command.env(OWN, own(temp));
        match &options.tools {
            Some(tools) => command.env(KEPT, tools),
            None => command.env_remove(KEPT),
        };
        command.arg(HELPER);
        // Windows' own TLS does not work with a restricted token.
        let mut settings = vec![("http.sslBackend", "openssl")];
        if let Ok(user) = &self.account {
            command.args(["--as-user", &user.account.name]);
            // Git refuses to work in a folder that belongs to another user.
            settings.push(("safe.directory", "*"));
            if let Some(proxy) = &self.proxy {
                command.envs(proxy.variables());
            }
        }
        set_git(&mut command, &settings);
        command.arg(&self.identity);
        command
    }
}

/// Adds settings for Git to the ones that the environment may already have.
fn set_git(command: &mut Command, settings: &[(&str, &str)]) {
    let count = env::var("GIT_CONFIG_COUNT").ok();
    let mut count: u32 = count.and_then(|count| count.parse().ok()).unwrap_or(0);
    for (key, value) in settings {
        command.env(format!("GIT_CONFIG_KEY_{count}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{count}"), value);
        count += 1;
    }
    command.env("GIT_CONFIG_COUNT", count.to_string());
}

/// Chooses the user of a project from those that the setup made. Without one of its own, a project
/// still runs without network.
fn choose_user(accounts: Accounts, options: &Options) -> User {
    let shared = |everyone: String, reason: String| User {
        account: accounts.shared.clone(),
        everyone,
        shared: Some(reason),
    };
    let Some(group) = accounts.group.clone() else {
        let reason = "run `pony sandbox --setup` once more, which adds a user for each project";
        return shared(accounts.shared.sid.clone(), reason.into());
    };
    let names: Vec<_> = accounts.own.iter().map(|own| own.name.as_str()).collect();
    let name = match pool::choose(&names, &options.root, !options.write.is_empty()) {
        Ok(name) => name,
        Err(error) => {
            return shared(
                group,
                format!("Pony cannot choose a user for the project: {error}"),
            );
        }
    };
    let own = accounts
        .own
        .iter()
        .find(|own| name.as_ref() == Some(&own.name));
    match own {
        Some(own) => User {
            account: own.clone(),
            everyone: group,
            shared: None,
        },
        None => shared(
            group,
            "other projects have all the sandbox users. Delete one that you do not need".into(),
        ),
    }
}

/// The sandbox user of the project, if it is set up and really has no network.
fn find_account(program: &Path, identity: &str, options: &Options) -> Result<User, String> {
    let accounts = match Accounts::load() {
        Ok(Some(accounts)) => accounts,
        Ok(None) => return Err("run `pony sandbox --setup` once to block it".into()),
        Err(error) => return Err(format!("cannot read the saved sandbox user: {error}")),
    };
    let user = choose_user(accounts, options);
    let check = || {
        // The user starts Pony, and the check runs it with the restricted token too.
        let (everyone, reader) = (Sid::parse(&user.everyone)?, Sid::parse(&reader())?);
        let sids = [&everyone, &reader];
        if !has_entries(program, &sids)? {
            change(program, &entries(&sids, READ_ACCESS, false))?;
        }
        io::Result::Ok(())
    };
    let result = check().map_err(|error| error.to_string());
    match result.and_then(|()| account::check_block(program, &user, identity)) {
        Ok(()) => Ok(user),
        Err(error) => Err(format!(
            "the block does not work: {error}. `pony sandbox --setup` may repair it"
        )),
    }
}

/// Takes the sandbox users out of the permissions of all folders that Pony opened for it. What is
/// left over in a folder that cannot be changed does no harm once the users are gone, so problems
/// here do not stop the rest.
pub fn close_folders(home: &Path) -> io::Result<()> {
    let Ok(Some(accounts)) = Accounts::load() else {
        return Ok(());
    };
    let users = accounts.identities().into_iter().map(Sid::parse);
    let users = users.collect::<io::Result<Vec<_>>>()?;
    let mut folders = vec![env::current_exe()?];
    if let Ok(notes) = fs::read_dir(home.join("sandbox")) {
        for note in notes.flatten() {
            if note.file_name().to_string_lossy().starts_with("user-") {
                if let Ok(folder) = fs::read_to_string(note.path()) {
                    folders.push(folder.into());
                }
                let _ = fs::remove_file(note.path());
            }
        }
    }
    let mut above: Vec<PathBuf> = Vec::new();
    for folder in &folders {
        above.extend(folder.ancestors().skip(1).map(PathBuf::from));
    }
    above.sort();
    above.dedup();
    for folder in folders {
        let remove = removals(&folder, &users);
        if !remove.is_empty() {
            let _ = change(&folder, &remove);
        }
    }
    for folder in above {
        // Those outside the person's own folder were never changed, and may not be readable.
        let remove = removals(&folder, &users);
        if !remove.is_empty() {
            let _ = change_only(&folder, &remove);
        }
    }
    Ok(())
}

/// Entries that take away what a folder grants the users.
fn removals(folder: &Path, users: &[Sid]) -> Vec<EXPLICIT_ACCESS_W> {
    let known = users
        .iter()
        .filter(|user| has_entry(folder, user, false).unwrap_or(false));
    let mut entries = entries(&known.collect::<Vec<_>>(), 0, false);
    for entry in &mut entries {
        entry.grfAccessMode = REVOKE_ACCESS;
    }
    entries
}

/// The folder of the session, which holds the temporary one.
fn own(temp: &Path) -> &Path {
    temp.parent().unwrap_or(temp)
}

/// Resolves links, without the prefix that Windows adds.
fn plain(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    let text = path.to_str()?;
    Some(text.strip_prefix(r"\\?\").unwrap_or(text).into())
}

/// Lets identities use a folder. Windows copies the entries to every file in it, which can take a
/// while, so a note says when that was finished.
fn open(sids: &[&Sid], name: &str, folder: &Path, access: u32, home: &Path) -> io::Result<()> {
    let notes = home.join("sandbox");
    // The second identity is a sandbox user or their group. [`close_folders`] looks for this name.
    let prefix = if sids.len() > 1 { "user-" } else { "" };
    let note = notes.join(format!("{prefix}{name}-{}", identity(folder)));
    if note.exists() && has_entries(folder, sids)? {
        return Ok(());
    }
    change(folder, &entries(sids, access, folder.is_dir()))?;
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

fn missing() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "no command")
}

/// Does what Pony started itself for.
pub fn run_helper(mut args: impl Iterator<Item = OsString>) -> io::Result<i32> {
    let first = args.next().ok_or_else(missing)?;
    match first.to_string_lossy().as_ref() {
        "--as-user" => {
            let user = args.next().ok_or_else(missing)?;
            account::launch(&user, &args.next().ok_or_else(missing)?, args)
        }
        ALONE => {
            let identity = args.next().ok_or_else(missing)?;
            guard::close_threads()?;
            run_restricted(&identity.to_string_lossy(), true, args)
        }
        "--connect" => account::connect(args.next()),
        "--setup" => admin::run(false, args.next()),
        "--remove" => admin::run(true, args.next()),
        identity => run_restricted(identity, false, args),
    }
}

/// Permissions from the way that Windows writes them.
fn descriptor(text: &str) -> io::Result<Local> {
    let mut descriptor = null_mut();
    // SAFETY: the text ends with a zero, and `Local` frees the result.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(text).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    Ok(Local(descriptor))
}

/// The entries of a descriptor, which are only valid as long as it is.
fn list(descriptor: &Local) -> io::Result<*mut ACL> {
    let (mut present, mut list, mut defaulted) = (0, null_mut(), 0);
    // SAFETY: the descriptor is valid while `Local` lives, and the call only reads it.
    check(unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut list, &mut defaulted)
    })?;
    Ok(list)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_folder_has_its_own_identity() {
        let a = identity(Path::new(r"C:\a"));
        assert_eq!(a, identity(Path::new(r"c:\A")));
        assert_ne!(a, identity(Path::new(r"C:\b")));
        assert!(Sid::parse(&a).is_ok());
    }
}
