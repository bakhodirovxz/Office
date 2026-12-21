//! A memory limit the OS enforces on a child process, so a tool that asks for tens of GB between two watchdog samples is refused
//! by the kernel instead of pushing the host into swap. All `unsafe` is in `sys.rs`.
//!
//! Use: call `limit_command` before `spawn` (it does the work on Linux), then `Contained::new(&child, mem_mb)` right after
//! `spawn` (it does the work on Windows). Both are safe to call on every platform; where a platform has no mechanism they do
//! nothing. Keep the `Contained` alive while the child runs: dropping it kills the child on Windows (kill-on-close).
#[allow(unsafe_code)]
mod sys;

use std::process::{Child, Command};

/// Cap the data segment of the process `cmd` will start at `mem_mb` MB (Linux `RLIMIT_DATA`: private writable memory, which is
/// what a runaway allocation is; file mappings and address-space reservations are not counted). No-op elsewhere.
pub fn limit_command(cmd: &mut Command, mem_mb: u64) {
    sys::limit_command(cmd, mem_mb);
}

/// The Windows Job Object a child runs in: kill-on-close and a per-process commit limit of `mem_mb` MB.
pub struct Contained(sys::Job);

impl Contained {
    /// `None` when the OS refuses (a parent job that does not allow nesting, or a platform without the mechanism); the caller's
    /// own watchdog still applies then.
    pub fn new(child: &Child, mem_mb: u64) -> Option<Contained> {
        sys::Job::new(child, mem_mb).map(Contained)
    }

    /// Did the child run into the memory limit? Windows: the job's completion port got a process-memory-limit message (a tool
    /// whose commit is refused usually aborts, so its exit status does not say why). `exit_code` is unused today.
    pub fn memory_limit_hit(&self, exit_code: Option<i32>) -> bool {
        self.0.memory_limit_hit(exit_code)
    }
}
