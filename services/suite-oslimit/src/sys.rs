//! The only unsafe code of the crate: Win32 Job Object calls and `setrlimit` in `pre_exec`.
#[cfg(not(windows))]
use std::process::Child;
use std::process::Command;

#[cfg(windows)]
pub use win::Job;

#[cfg(not(windows))]
pub struct Job;

#[cfg(not(windows))]
impl Job {
    pub fn new(_child: &Child, _mem_mb: u64) -> Option<Job> {
        None
    }
    pub fn memory_limit_hit(&self, _exit_code: Option<i32>) -> bool {
        false
    }
}

#[cfg(target_os = "linux")]
pub fn limit_command(cmd: &mut Command, mem_mb: u64) {
    use std::os::unix::process::CommandExt;
    let bytes = mem_mb.saturating_mul(1 << 20) as libc::rlim_t;
    // SAFETY: the closure runs in the forked child before exec and only calls `setrlimit`, which is async-signal-safe; it
    // allocates nothing and touches no lock.
    unsafe {
        cmd.pre_exec(move || {
            let lim = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            if libc::setrlimit(libc::RLIMIT_DATA, &lim) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn limit_command(_cmd: &mut Command, _mem_mb: u64) {}

#[cfg(windows)]
mod win {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::IO::{
        CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectAssociateCompletionPortInformation,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// `JOB_OBJECT_MSG_PROCESS_MEMORY_LIMIT`: posted to the job's completion port when a process tries to commit past its limit.
    const MSG_PROCESS_MEMORY_LIMIT: u32 = 9;

    /// The job handle and the completion port that reports its limit violations.
    pub struct Job(HANDLE, HANDLE);

    // SAFETY: both are kernel object references usable from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new(child: &Child, mem_mb: u64) -> Option<Job> {
            // SAFETY: plain Win32 calls on handles we own; the structs are fully initialised plain-old-data and the sizes
            // passed are their sizes.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                let job = Job(h, std::ptr::null_mut()); // closes what it holds on every early return below
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit =
                    (mem_mb.saturating_mul(1 << 20)).min(usize::MAX as u64) as usize;
                if SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return None;
                }
                let mut job = job;
                // the violation report is best effort: without the port the limit still holds
                let port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1);
                if !port.is_null() {
                    let assoc = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
                        CompletionKey: std::ptr::null_mut(),
                        CompletionPort: port,
                    };
                    if SetInformationJobObject(
                        h,
                        JobObjectAssociateCompletionPortInformation,
                        (&raw const assoc).cast(),
                        size_of::<JOBOBJECT_ASSOCIATE_COMPLETION_PORT>() as u32,
                    ) != 0
                    {
                        job.1 = port;
                    } else {
                        CloseHandle(port);
                    }
                }
                if AssignProcessToJobObject(h, child.as_raw_handle() as HANDLE) == 0 {
                    return None;
                }
                Some(job)
            }
        }

        pub fn memory_limit_hit(&self, _exit_code: Option<i32>) -> bool {
            if self.1.is_null() {
                return false;
            }
            // SAFETY: the port is ours; the out-pointers are valid locals; a zero timeout never blocks.
            unsafe {
                loop {
                    let (mut msg, mut key, mut ov): (u32, usize, *mut OVERLAPPED) =
                        (0, 0, std::ptr::null_mut());
                    if GetQueuedCompletionStatus(self.1, &mut msg, &mut key, &mut ov, 0) == 0 {
                        return false;
                    }
                    if msg == MSG_PROCESS_MEMORY_LIMIT {
                        return true;
                    }
                }
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handles are ours and closed once; closing the job kills the tool (kill-on-close).
            unsafe {
                CloseHandle(self.0);
                if !self.1.is_null() {
                    CloseHandle(self.1);
                }
            }
        }
    }
}
