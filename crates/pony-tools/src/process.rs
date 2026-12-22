//! Running a command so that everything it started can be stopped.

use std::{io, process::ExitStatus, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::{Instant, sleep_until, timeout_at},
};
use tokio_util::sync::CancellationToken;

pub enum End {
    Exited(ExitStatus),
    TimedOut,
    Cancelled,
}

/// Runs a command and sends its output as it arrives. When it returns, no process that the command
/// started is left running, apart from ones that detached on purpose.
pub async fn run(
    command: Command,
    timeout: Duration,
    cancel: &CancellationToken,
    mut on_output: impl FnMut(&[u8]),
) -> io::Result<End> {
    run_with_input(command, None, timeout, cancel, |chunk, _| on_output(chunk)).await
}

/// Like [`run`], and gives the command an input. `on_output` also gets whether the output is error
/// output.
pub async fn run_with_input(
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &CancellationToken,
    mut on_output: impl FnMut(&[u8], bool),
) -> io::Result<End> {
    command
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    // Dropping the group kills it, also when this future is dropped halfway.
    let group = Group::new(&child)?;

    let (sender, mut chunks) = unbounded_channel();
    tokio::spawn(forward(child.stdout.take(), false, sender.clone()));
    tokio::spawn(forward(child.stderr.take(), true, sender));
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        // The command may end without reading it.
        tokio::spawn(async move { pipe.write_all(&input).await });
    }

    let deadline = Instant::now() + timeout;
    let end = loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break End::Cancelled,
            () = sleep_until(deadline) => break End::TimedOut,
            Some((chunk, is_error)) = chunks.recv() => on_output(&chunk, is_error),
            status = child.wait() => break End::Exited(status?),
        }
    };
    drop(group);
    // Read what is left in the pipes. A detached process could hold them open, so don't wait long.
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Ok(Some((chunk, is_error))) = timeout_at(deadline, chunks.recv()).await {
        on_output(&chunk, is_error);
    }
    if !matches!(end, End::Exited(_)) {
        let _ = child.wait().await;
    }
    Ok(end)
}

async fn forward(
    pipe: Option<impl AsyncRead + Unpin>,
    is_error: bool,
    sender: UnboundedSender<(Vec<u8>, bool)>,
) {
    let Some(mut pipe) = pipe else { return };
    let mut buffer = vec![0; 16 * 1024];
    while let Ok(len @ 1..) = pipe.read(&mut buffer).await {
        if sender.send((buffer[..len].to_vec(), is_error)).is_err() {
            break;
        }
    }
}

#[cfg(unix)]
struct Group(nix::unistd::Pid);

#[cfg(unix)]
impl Group {
    fn new(child: &Child) -> io::Result<Self> {
        let id = child.id().and_then(|id| i32::try_from(id).ok());
        id.map(|id| Group(nix::unistd::Pid::from_raw(id)))
            .ok_or_else(|| io::Error::other("the command has no process id"))
    }
}

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        // This fails if nothing is left in the group, which is fine.
        let _ = nix::sys::signal::killpg(self.0, nix::sys::signal::Signal::SIGKILL);
    }
}

/// A job object that kills its processes when its handle is closed.
#[cfg(windows)]
struct Group(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle can be used from any thread.
#[cfg(windows)]
unsafe impl Send for Group {}
#[cfg(windows)]
unsafe impl Sync for Group {}

#[cfg(windows)]
impl Group {
    fn new(child: &Child) -> io::Result<Self> {
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("the command has no process handle"))?;
        // SAFETY: the arguments are valid for each call, and `limits` outlives its use. The job
        // handle is owned by `group`, which closes it on every path.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let group = Group(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            );
            if set == 0 || AssignProcessToJobObject(job, process) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(group)
        }
    }
}

#[cfg(windows)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and closed only here.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
