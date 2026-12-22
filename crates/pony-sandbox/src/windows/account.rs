//! The Windows user that commands run as when they must not use the network.
//!
//! Firewall rules can name a user, but not a restricted token. So Pony starts itself as this user,
//! and that second Pony starts the command with a restricted token, as it does without the user.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::Read,
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
            CreateProcessWithLogonW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION,
            ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess,
            WaitForSingleObject,
        },
    },
};

use super::{Handle, Local, check, command_line, standard_handles, wide};
use crate::HELPER;

/// Holds the command for the second Pony. Windows allows only a short command line there.
pub const COMMAND: &str = "PONY_SANDBOX_COMMAND";
/// How long the check of the network block may take.
const CHECK_TIME: Duration = Duration::from_secs(20);

/// What `pony sandbox --setup` leaves behind.
#[derive(Clone, Debug)]
pub struct Account {
    pub sid: String,
    pub name: String,
    pub password: String,
}

/// The folder for the password. Commands cannot read it, and the file is encrypted as well.
pub fn folder() -> io::Result<PathBuf> {
    let missing = || io::Error::other("LOCALAPPDATA is not set");
    let local = env::var_os("LOCALAPPDATA").ok_or_else(missing)?;
    Ok(PathBuf::from(local).join("Pony").join("sandbox"))
}

fn file() -> io::Result<PathBuf> {
    Ok(folder()?.join("user"))
}

impl Account {
    /// `None` if the setup was not done.
    pub fn load() -> io::Result<Option<Self>> {
        let data = match fs::read(file()?) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let text = String::from_utf8(protect(&data, false)?).map_err(io::Error::other)?;
        let mut lines = text.lines().map(str::to_owned);
        match (lines.next(), lines.next(), lines.next()) {
            (Some(sid), Some(name), Some(password)) => Ok(Some(Account {
                sid,
                name,
                password,
            })),
            _ => Err(io::Error::other("the saved sandbox user is damaged")),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let text = format!("{}\n{}\n{}\n", self.sid, self.name, self.password);
        fs::create_dir_all(folder()?)?;
        fs::write(file()?, protect(text.as_bytes(), true)?)
    }

    pub fn forget() -> io::Result<()> {
        match fs::remove_file(file()?) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // Only if nothing else is in them.
        let folder = folder()?;
        let _ = fs::remove_dir(&folder);
        let _ = folder.parent().map(fs::remove_dir);
        Ok(())
    }
}

/// Encrypts data so that only the current Windows user can decrypt it, or decrypts it.
fn protect(data: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: `input` describes `data`, which the functions only read, and `Local` frees the
    // output after it was copied.
    unsafe {
        check(match encrypt {
            true => CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output),
            false => CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            ),
        })?;
        let _memory = Local(output.pbData.cast());
        Ok(std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec())
    }
}

/// Tries to connect from inside the sandbox to a port of this computer. `Ok` means that Windows
/// refused it, as it should.
pub fn check_block(program: &Path, identity: &str) -> Result<(), String> {
    // Any port below the ones that commands may use will do.
    let listener =
        (20_000..21_000).find_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok());
    let listener = listener.ok_or("no port is free for a test")?;
    let port = listener.local_addr().map_err(|error| error.to_string())?;
    let mut command = Command::new(program);
    command.args([HELPER, "--as-user", identity]).arg(program);
    command.args([HELPER, "--connect", &port.port().to_string()]);
    if let Some(windows) = env::var_os("SystemRoot") {
        command.current_dir(windows);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < CHECK_TIME => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the test took too long".into());
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut message = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut message);
    }
    match message.trim() {
        "" => Err(format!("the test ended with {status}")),
        message => Err(message.into()),
    }
}

/// The inside of [`check_block`].
pub fn connect(port: Option<OsString>) -> io::Result<i32> {
    let port = port.and_then(|port| port.to_str()?.parse().ok());
    let port: u16 = port.ok_or(io::ErrorKind::InvalidInput)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    match TcpStream::connect_timeout(&address, Duration::from_secs(5)) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(0),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::other("a test command could use the network")),
    }
}

/// Starts Pony again as the sandbox user, to run a command there, and waits for it.
pub fn launch(identity: &OsStr, args: impl Iterator<Item = OsString>) -> io::Result<i32> {
    let account = Account::load()?;
    let account = account.ok_or_else(|| io::Error::other("the sandbox user is not set up"))?;
    let command = String::from_utf16(&command_line(args)).map_err(io::Error::other)?;
    let program = env::current_exe()?;
    let words = [program.as_os_str(), OsStr::new(HELPER), identity];
    let mut line = command_line(words.into_iter().map(OsString::from));
    line.push(0);

    let mut environment: Vec<u16> = Vec::new();
    let own = env::vars_os().filter(|(name, _)| name != COMMAND);
    for (name, value) in own.chain([(COMMAND.into(), command.into())]) {
        environment.extend(name.encode_wide());
        environment.push(b'='.into());
        environment.extend(value.encode_wide());
        environment.push(0);
    }
    environment.push(0);

    let handles = standard_handles()?;
    let job = job()?;
    // SAFETY: zero is valid for these structures, all texts end with a zero, and everything lives
    // until the process was created. `Handle` closes the handles.
    unsafe {
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdInput = handles[0];
        startup.hStdOutput = handles[1];
        startup.hStdError = handles[2];
        let mut process: PROCESS_INFORMATION = std::mem::zeroed();
        check(CreateProcessWithLogonW(
            wide(&account.name).as_ptr(),
            wide(".").as_ptr(),
            wide(&account.password).as_ptr(),
            u32::from(env::var_os("PONY_PROBE_PROFILE").is_some()),
            wide(&program).as_ptr(),
            line.as_mut_ptr(),
            CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            wide(env::current_dir()?).as_ptr(),
            &startup,
            &mut process,
        ))?;
        let (child, main) = (Handle(process.hProcess), Handle(process.hThread));
        // The service that starts it does not put it into the job of this process.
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

/// A job that ends the second Pony together with this one.
fn job() -> io::Result<Handle> {
    // SAFETY: the structure lives until the call returns, and `Handle` closes the job.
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
        Ok(job)
    }
}
