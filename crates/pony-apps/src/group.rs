//! A process and everything it started.

use std::io;

/// Ends all its processes when it is dropped.
#[cfg(unix)]
pub struct Group(nix::unistd::Pid);

#[cfg(unix)]
impl Group {
    /// The process must have been started as the first one of a process group.
    pub fn new(child: &tokio::process::Child) -> io::Result<Self> {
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
pub struct Group(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle can be used from any thread.
#[cfg(windows)]
unsafe impl Send for Group {}
#[cfg(windows)]
unsafe impl Sync for Group {}

#[cfg(windows)]
impl Group {
    pub fn new(child: &tokio::process::Child) -> io::Result<Self> {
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

    /// The processes that run now.
    pub fn processes(&self) -> Vec<u32> {
        use windows_sys::Win32::System::JobObjects::{
            JobObjectBasicProcessIdList, QueryInformationJobObject,
        };
        // Two counts of 32 bits, and then the numbers.
        let mut list = vec![0_usize; 1025];
        let size = size_of_val(&list[..]) as u32;
        // SAFETY: the memory is as large as `size` says, and aligned for the structure.
        let done = unsafe {
            QueryInformationJobObject(
                self.0,
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size,
                std::ptr::null_mut(),
            )
        };
        if done == 0 {
            return Vec::new();
        }
        // SAFETY: the list starts with these two numbers.
        let [_, count] = unsafe { *list.as_ptr().cast::<[u32; 2]>() };
        let first = 8 / size_of::<usize>();
        let ids = list[first..].iter().take(count as usize);
        ids.map(|id| *id as u32).collect()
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
