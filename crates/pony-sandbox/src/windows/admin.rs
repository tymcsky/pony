//! The one-time setup that needs an administrator: Windows users for commands, and firewall
//! rules for these users.

use std::{
    env,
    ffi::OsString,
    fs, io,
    path::PathBuf,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{
        ERROR_ALIAS_EXISTS, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_MEMBER_IN_ALIAS,
        ERROR_NO_SUCH_ALIAS, HANDLE,
    },
    NetworkManagement::NetManagement::{
        LOCALGROUP_INFO_1, LOCALGROUP_MEMBERS_INFO_0, NERR_GroupExists, NERR_GroupNotFound,
        NERR_UserExists, NERR_UserNotFound, NetLocalGroupAdd, NetLocalGroupAddMembers,
        NetLocalGroupDel, NetUserAdd, NetUserDel, NetUserSetInfo, UF_DONT_EXPIRE_PASSWD,
        UF_PASSWD_CANT_CHANGE, UF_SCRIPT, USER_INFO_1, USER_INFO_1003, USER_PRIV_USER,
    },
    Security::{
        LookupAccountNameW, LookupAccountSidW, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
        TokenElevation, TokenUser,
    },
    System::{
        Registry::{HKEY_LOCAL_MACHINE, REG_DWORD, RegDeleteKeyValueW, RegSetKeyValueW},
        Threading::{
            GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
        },
    },
    UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
};

use super::{
    Handle, Sid,
    account::{Account, Accounts},
    check, check_code, command_line, filters, identity, information, sid_text, wide,
};
use crate::HELPER;

/// Users that this key names do not appear on the sign-in screen.
const HIDDEN: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\SpecialAccounts\UserList";
const USERS: &str = "S-1-5-32-545";
/// How many projects can have a user of their own.
const OWN_USERS: usize = 16;

fn own_token() -> io::Result<Handle> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `token` receives a handle that `Handle` closes.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    Ok(Handle(token))
}

fn own_sid() -> io::Result<String> {
    let user = information(&own_token()?, TokenUser)?;
    // SAFETY: Windows filled the memory with this structure.
    unsafe { sid_text((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

fn is_elevated() -> io::Result<bool> {
    let elevation = information(&own_token()?, TokenElevation)?;
    // SAFETY: Windows filled the memory with this structure.
    Ok(unsafe { (*elevation.as_ptr().cast::<TOKEN_ELEVATION>()).TokenIsElevated != 0 })
}

/// The name of the shared sandbox user. The other names start with it. Each person who uses the computer gets another one.
fn user_name(own_sid: &str) -> String {
    let last = identity(std::path::Path::new(own_sid));
    let number: u32 = last
        .rsplit('-')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or(0);
    format!("pony-{number:08x}")
}

/// The names of the users that belong to one project each.
fn own_names(name: &str) -> impl Iterator<Item = String> {
    (1..=OWN_USERS).map(move |number| format!("{name}-{number:02}"))
}

fn group_name(name: &str) -> String {
    format!("{name}-all")
}

/// What the setup changes, for the person to read before they approve it.
pub fn describe(remove: bool) -> io::Result<String> {
    let name = user_name(&own_sid()?);
    Ok(match remove {
        false => format!(
            "This lets Pony keep commands off the network, and each project apart from the \
             others. As\nadministrator, it changes three things in Windows:\n\n  \
             1. It adds local Windows users with random passwords: {name}, and {name}-01 to\n     \
             {name}-{OWN_USERS}, which belong to one project each. They are no administrators.\n     \
             Commands run as these users. The group {group} holds all of them.\n  \
             2. It hides them from the sign-in screen, with values in the registry under\n     \
             HKLM\\{HIDDEN}\n  \
             3. It adds {count} firewall rules named \"Pony sandbox\". They apply only to these\n     \
             users: they cannot reach the network or be reached from it. Your own programs are\n     \
             not affected.\n\n\
             One gap stays: Windows still looks up names for commands, so a command could hide a \
             little\ndata in the name of a site.\n\n\
             Without administrator rights, it also saves the passwords, encrypted for your Windows \
             user, in\n%LOCALAPPDATA%\\Pony\\sandbox. When you use Pony in a project, one of the \
             users gets access to that\nproject, and the group to installed development tools such \
             as .cargo.\n\n\
             To undo all of this, run `pony sandbox --remove`.",
            count = filters::COUNT,
            group = group_name(&name),
        ),
        true => format!(
            "This undoes `pony sandbox --setup`. As administrator, it removes:\n\n  \
             1. the firewall rules named \"Pony sandbox\" that apply to the users below\n  \
             2. the registry values that hide them from the sign-in screen\n  \
             3. the Windows users {name} and {name}-01 to {name}-{OWN_USERS}, and their group\n\n\
             It also deletes the saved passwords, and removes these users from the permissions of \
             your folders.\nCommands can use the network again after this."
        ),
    })
}

/// Makes the changes. Windows asks the person for approval, unless Pony already runs as
/// administrator.
pub fn change(remove: bool) -> io::Result<()> {
    let sid = own_sid()?;
    if is_elevated()? {
        return apply(remove, &sid);
    }
    let report = report()?;
    let _ = fs::remove_file(&report);
    let action = if remove { "--remove" } else { "--setup" };
    let words = [HELPER, action, &sid].map(OsString::from);
    let mut arguments = command_line(words.into_iter());
    arguments.push(0);
    let program = wide(env::current_exe()?);
    let verb = wide("runas");
    // SAFETY: zero is valid for the structure, and what it points to lives until the call returns.
    // `Handle` closes the handle of the process.
    let code = unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = program.as_ptr();
        info.lpParameters = arguments.as_ptr();
        // Without a window.
        info.nShow = 0;
        if ShellExecuteExW(&mut info) == 0 {
            let error = io::Error::last_os_error();
            return Err(match error.raw_os_error() {
                Some(code) if code == ERROR_CANCELLED as i32 => {
                    io::Error::other("it was not approved, so nothing changed")
                }
                _ => error,
            });
        }
        let process = Handle(info.hProcess);
        WaitForSingleObject(process.0, INFINITE);
        let mut code = 0;
        check(GetExitCodeProcess(process.0, &mut code))?;
        code
    };
    let message = fs::read_to_string(&report);
    let _ = fs::remove_file(&report);
    match (code, message) {
        (0, _) => Ok(()),
        (_, Ok(message)) => Err(io::Error::other(message)),
        (code, Err(_)) => Err(io::Error::other(format!(
            "the setup ended with code {code}"
        ))),
    }
}

/// Where the elevated Pony, which has no window, says what went wrong.
fn report() -> io::Result<PathBuf> {
    let folder = super::account::folder()?;
    fs::create_dir_all(&folder)?;
    Ok(folder.join("setup-error.txt"))
}

/// The part that runs as administrator.
pub fn run(remove: bool, person: Option<OsString>) -> io::Result<i32> {
    let person = person.unwrap_or_default().to_string_lossy().into_owned();
    let result = match own_sid()? == person {
        true => apply(remove, &person),
        // Only the person themselves can decrypt the password later.
        false => Err(io::Error::other(
            "it was approved with another Windows user. The user who runs Pony has to be an \
             administrator for the setup",
        )),
    };
    if let Err(error) = &result {
        fs::write(report()?, error.to_string())?;
    }
    Ok(i32::from(result.is_err()))
}

fn apply(remove: bool, person: &str) -> io::Result<()> {
    let name = user_name(person);
    if remove {
        return take_back(&name);
    }
    let result = set_up(&name);
    if result.is_err() {
        // Leave nothing behind that does not work.
        let _ = take_back(&name);
    }
    result
}

fn step(what: &'static str) -> impl Fn(io::Error) -> io::Error {
    move |error| io::Error::other(format!("cannot {what}: {error}"))
}

fn set_up(name: &str) -> io::Result<()> {
    let shared = account(name)?;
    let own = own_names(name).map(|name| account(&name));
    let own = own.collect::<io::Result<Vec<_>>>()?;
    let all = || [&shared].into_iter().chain(&own);
    let group = add_group(&group_name(name), all()).map_err(step("add the group"))?;
    let sids: Vec<_> = all().map(|account| account.sid.as_str()).collect();
    filters::add(&sids).map_err(step("add the firewall rules"))?;
    for account in all() {
        hide(&account.name).map_err(step("change the sign-in screen"))?;
    }
    let accounts = Accounts {
        shared,
        group: Some(group),
        own,
    };
    accounts.save().map_err(step("save the passwords"))
}

fn account(name: &str) -> io::Result<Account> {
    let password = password()?;
    add_user(name, &password).map_err(step("add a Windows user"))?;
    Ok(Account {
        sid: lookup(name).map_err(step("find a Windows user"))?,
        name: name.into(),
        password,
    })
}

fn take_back(name: &str) -> io::Result<()> {
    // The rules go last, so that no user ever exists without them.
    let sid = lookup(name).ok();
    for name in own_names(name).chain([name.into()]) {
        show(&name).map_err(step("change the sign-in screen"))?;
        delete_user(&name).map_err(step("delete a Windows user"))?;
    }
    delete_group(&group_name(name)).map_err(step("delete the group"))?;
    if let Some(sid) = sid {
        filters::remove(&sid).map_err(step("remove the firewall rules"))?;
    }
    Accounts::forget().map_err(step("delete the saved passwords"))
}

/// Adds the group of all sandbox users, and says what its identifier is.
fn add_group<'a>(name: &str, members: impl Iterator<Item = &'a Account>) -> io::Result<String> {
    let text = wide(name);
    let about = wide("The users that run commands for Pony. Remove: pony sandbox --remove");
    let info = LOCALGROUP_INFO_1 {
        lgrpi1_name: text.as_ptr().cast_mut(),
        lgrpi1_comment: about.as_ptr().cast_mut(),
    };
    // SAFETY: the structure has the layout that the level stands for, and lives until the call
    // returns.
    let code = unsafe { NetLocalGroupAdd(null(), 1, (&raw const info).cast(), null_mut()) };
    if ![NERR_GroupExists, ERROR_ALIAS_EXISTS].contains(&code) {
        check_code(code)?;
    }
    for member in members {
        add_member(&text, &Sid::parse(&member.sid)?)?;
    }
    lookup(name)
}

/// Adds a user to a group, whose name ends with a zero.
fn add_member(group: &[u16], user: &Sid) -> io::Result<()> {
    let member = LOCALGROUP_MEMBERS_INFO_0 {
        lgrmi0_sid: user.get(),
    };
    let member = (&raw const member).cast();
    // SAFETY: the structure has the layout that the level stands for, and lives until the call
    // returns.
    match unsafe { NetLocalGroupAddMembers(null(), group.as_ptr(), 0, member, 1) } {
        ERROR_MEMBER_IN_ALIAS => Ok(()),
        code => check_code(code),
    }
}

fn delete_group(name: &str) -> io::Result<()> {
    // SAFETY: the name ends with a zero.
    let code = unsafe { NetLocalGroupDel(null(), wide(name).as_ptr()) };
    match [NERR_GroupNotFound, ERROR_NO_SUCH_ALIAS].contains(&code) {
        true => Ok(()),
        false => check_code(code),
    }
}

/// 32 random characters, with all the kinds that a password policy can ask for.
fn password() -> io::Result<String> {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let random = bytes.map(|byte| char::from(LETTERS[usize::from(byte % 64)]));
    Ok(random.into_iter().chain("aA1!".chars()).collect())
}

fn add_user(name: &str, password: &str) -> io::Result<()> {
    let (name, password) = (wide(name), wide(password));
    let about = wide("Runs commands for Pony without network. Remove: pony sandbox --remove");
    let info = USER_INFO_1 {
        usri1_name: name.as_ptr().cast_mut(),
        usri1_password: password.as_ptr().cast_mut(),
        usri1_password_age: 0,
        usri1_priv: USER_PRIV_USER,
        usri1_home_dir: null_mut(),
        usri1_comment: about.as_ptr().cast_mut(),
        usri1_flags: UF_SCRIPT | UF_DONT_EXPIRE_PASSWD | UF_PASSWD_CANT_CHANGE,
        usri1_script_path: null_mut(),
    };
    // SAFETY: the structures have the layout that the levels stand for, and live until the calls
    // return.
    unsafe {
        let code = NetUserAdd(null(), 1, (&raw const info).cast(), null_mut());
        if code == NERR_UserExists {
            let info = USER_INFO_1003 {
                usri1003_password: password.as_ptr().cast_mut(),
            };
            let info = (&raw const info).cast();
            check_code(NetUserSetInfo(
                null(),
                name.as_ptr(),
                1003,
                info,
                null_mut(),
            ))?;
        } else {
            check_code(code)?;
        }
        // Only members of this group may sign in here. Its name depends on the language.
        let group = Sid::parse(USERS)?;
        let (mut text, mut domain) = ([0_u16; 256], [0_u16; 256]);
        let (mut len, mut domain_len, mut kind) = (256, 256, 0);
        check(LookupAccountSidW(
            null(),
            group.get(),
            text.as_mut_ptr(),
            &mut len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        ))?;
        add_member(&text, &Sid::parse(&lookup_wide(&name)?)?)
    }
}

fn delete_user(name: &str) -> io::Result<()> {
    // SAFETY: the name ends with a zero.
    match unsafe { NetUserDel(null(), wide(name).as_ptr()) } {
        code if code == NERR_UserNotFound => Ok(()),
        code => check_code(code),
    }
}

fn lookup(name: &str) -> io::Result<String> {
    lookup_wide(&wide(name))
}

fn lookup_wide(name: &[u16]) -> io::Result<String> {
    let mut sid = [0_u64; 16];
    let mut domain = [0_u16; 256];
    let (mut len, mut domain_len, mut kind) = (size_of_val(&sid) as u32, 256, 0);
    // SAFETY: the name ends with a zero, and the lengths are the ones of the memory.
    unsafe {
        check(LookupAccountNameW(
            null(),
            name.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut len,
            domain.as_mut_ptr(),
            &mut domain_len,
            &mut kind,
        ))?;
        sid_text(sid.as_mut_ptr().cast())
    }
}

fn hide(name: &str) -> io::Result<()> {
    let zero = 0_u32;
    // SAFETY: the texts end with a zero, and the value has the length that is given.
    check_code(unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            wide(HIDDEN).as_ptr(),
            wide(name).as_ptr(),
            REG_DWORD,
            (&raw const zero).cast(),
            size_of_val(&zero) as u32,
        )
    })
}

fn show(name: &str) -> io::Result<()> {
    // SAFETY: the texts end with a zero.
    match unsafe {
        RegDeleteKeyValueW(
            HKEY_LOCAL_MACHINE,
            wide(HIDDEN).as_ptr(),
            wide(name).as_ptr(),
        )
    } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check_code(code),
    }
}
