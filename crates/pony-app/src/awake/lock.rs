//! What each operating system offers against falling asleep. All of them let go of it when the
//! process ends, however that happens.

#[cfg(unix)]
pub use unix::Lock;
#[cfg(windows)]
pub use windows::Lock;

/// The system shows it where it lists what keeps it awake. macOS only names the program.
#[cfg(not(target_os = "macos"))]
const REASON: &str = "Keep awake is on in Pony";

#[cfg(windows)]
mod windows {
    use std::{
        io,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };

    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest},
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    };

    /// The computer does not fall asleep by itself while this exists.
    pub struct Lock {
        /// Closing it withdraws the request.
        _request: OwnedHandle,
    }

    impl Lock {
        pub async fn take() -> io::Result<Self> {
            let mut reason: Vec<u16> = super::REASON.encode_utf16().chain([0]).collect();
            let context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: reason.as_mut_ptr(),
                },
            };
            // SAFETY: the context and its text, which ends with a zero, live until the call returns.
            let request = unsafe { PowerCreateRequest(&context) };
            if request == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the handle is valid, and nothing else owns it.
            let request = unsafe { OwnedHandle::from_raw_handle(request) };
            // SAFETY: the handle is that of a power request, and still open.
            if unsafe { PowerSetRequest(request.as_raw_handle(), PowerRequestSystemRequired) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(Lock { _request: request })
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::{io, process::Stdio, time::Duration};

    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, BufReader},
        process::{Child, Command},
        time::timeout,
    };

    /// Says that the lock is held, and then waits until Pony closes the input, or ends.
    const WAIT: &str = "echo held; exec cat";
    const PATIENCE: Duration = Duration::from_secs(10);

    /// The computer does not fall asleep by itself while this exists.
    pub struct Lock {
        /// It ends when its input is dropped with it.
        _holder: Child,
    }

    impl Lock {
        pub async fn take() -> io::Result<Self> {
            Self::hold(holder()).await
        }

        /// `holder` runs the command that is added to it, and holds the lock for as long.
        async fn hold(mut holder: Command) -> io::Result<Self> {
            let mut child = holder
                .args(["sh", "-c", WAIT])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| {
                    let name = holder.as_std().get_program().to_string_lossy();
                    io::Error::new(error.kind(), format!("{name} does not start: {error}"))
                })?;
            let output = child.stdout.take().expect("the output is piped");
            let mut line = String::new();
            timeout(PATIENCE, BufReader::new(output).read_line(&mut line)).await??;
            if line.trim() == "held" {
                return Ok(Lock { _holder: child });
            }
            let mut errors = child.stderr.take().expect("the errors are piped");
            let mut problem = String::new();
            timeout(PATIENCE, errors.read_to_string(&mut problem)).await??;
            Err(io::Error::other(
                problem.trim().trim_end_matches('.').to_owned(),
            ))
        }
    }

    #[cfg(target_os = "macos")]
    fn holder() -> Command {
        let mut command = Command::new("caffeinate");
        command.arg("-i");
        command
    }

    #[cfg(not(target_os = "macos"))]
    fn holder() -> Command {
        let mut command = Command::new("systemd-inhibit");
        // Some desktops do not look at "idle" before they send the computer to sleep.
        command.args(["--what=idle:sleep", "--mode=block", "--who=Pony"]);
        command.arg(format!("--why={}", super::REASON));
        command
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn the_holder_ends_with_the_lock() {
            let mut lock = Lock::hold(Command::new("env")).await.unwrap();
            assert!(lock._holder.try_wait().unwrap().is_none());
            drop(lock._holder.stdin.take());
            let ended = timeout(PATIENCE, lock._holder.wait()).await;
            assert!(ended.unwrap().unwrap().success());
        }

        #[tokio::test]
        async fn a_refusal_says_why() {
            let mut refuses = Command::new("sh");
            refuses.args(["-c", "echo 'Access denied.' >&2; exit 1"]);
            let error = Lock::hold(refuses).await.err().unwrap();
            assert_eq!(error.to_string(), "Access denied");
            let missing = Lock::hold(Command::new("pony-has-no-such-program")).await;
            assert!(missing.err().unwrap().to_string().contains("no-such"));
        }
    }
}
