//! The headless apply (PLAN phase 9, 6.4): the last editor left without handing over a copy that holds the whole log (a crash, a killed
//! tab), so the server builds the file from the room's snapshot and steps with the engine's CLI, as a subprocess with a deadline (the
//! converter's pattern; the server links no engine).
//!
//! The command is `<cli> coedit-apply <base-file> <steps.jsonl> -o <out-file>`: one `steps` payload per line, in log order. `docs-cli
//! coedit-apply` is stream A's (docs/phase9/steps.md); without it (`coedit_cli` unset) the server falls back to the newest snapshot,
//! saying so in the audit log, and makes no snapshots (the log is never compacted). The same tool builds the room's snapshots: a
//! `.json` output is a model snapshot (`docs_coedit::snapshot`).
use serde_json::value::RawValue;
use std::io::Read;
use std::path::PathBuf;

pub trait HeadlessApply: Send + Sync {
    /// The document of type `file_type` with `steps` applied to `base` (`base_model`: a model snapshot, else a file of that type),
    /// written as a file of that type or, `out_model`, as a model snapshot; or why it could not be made (the text never holds content).
    fn apply(
        &self,
        file_type: &str,
        base: &[u8],
        base_model: bool,
        steps: &[Box<RawValue>],
        out_model: bool,
    ) -> Result<Vec<u8>, String>;
}

pub struct CliApply {
    pub exe: PathBuf,
    pub timeout_s: u64,
    pub tmp: PathBuf,
    /// the OS memory cap of the engine process, MB (`engine_max_mem_mb`)
    pub mem_mb: u64,
}

impl HeadlessApply for CliApply {
    fn apply(
        &self,
        file_type: &str,
        base: &[u8],
        base_model: bool,
        steps: &[Box<RawValue>],
        out_model: bool,
    ) -> Result<Vec<u8>, String> {
        use std::process::{Command, Stdio};
        // a burst of closes (50 rooms at once) waits its turn instead of falling back to a stale copy (WP11 4.3); the wait is bounded
        // by the run's own deadline, every holder ends within it
        let _slot = engine_slot(std::time::Duration::from_secs(self.timeout_s))?;
        let mut tag = [0u8; 8];
        getrandom::getrandom(&mut tag).map_err(|e| e.to_string())?;
        let dir = self
            .tmp
            .join(format!("coedit-{}", crate::sessions::hex(&tag)));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let run = || -> Result<Vec<u8>, String> {
            let (b, s, o) = (
                // a model snapshot is read as one (`.json`, steps.md 4); the provider's file at seq 0 by its type
                dir.join(if base_model {
                    "base.json".to_string()
                } else {
                    format!("base.{file_type}")
                }),
                dir.join("steps.jsonl"),
                dir.join(if out_model {
                    "out.json".to_string()
                } else {
                    format!("out.{file_type}")
                }),
            );
            std::fs::write(&b, base).map_err(|e| e.to_string())?;
            let lines: Vec<&str> = steps.iter().map(|x| x.get()).collect();
            std::fs::write(&s, lines.join("\n")).map_err(|e| e.to_string())?;
            let mut cmd = Command::new(&self.exe);
            cmd.arg("coedit-apply")
                .arg(&b)
                .arg(&s)
                .arg("-o")
                .arg(&o)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            suite_oslimit::limit_command(&mut cmd, self.mem_mb);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = cmd
                .spawn()
                .map_err(|_| "the engine tool could not be started".to_string())?;
            let job = suite_oslimit::Contained::new(&child, self.mem_mb);
            let err = drain_stderr(child.stderr.take());
            let end = std::time::Instant::now() + std::time::Duration::from_secs(self.timeout_s);
            let st = loop {
                match child.try_wait() {
                    Ok(Some(s)) => break s,
                    Ok(None) if std::time::Instant::now() < end => {
                        std::thread::sleep(std::time::Duration::from_millis(25))
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("the engine tool ran out of time".into());
                    }
                }
            };
            if !st.success() {
                let err = err.join().unwrap_or_default();
                if mem_refused(job.as_ref(), &err) {
                    eprintln!(
                        "docserver: the engine tool used more than {} MB of memory and was stopped",
                        self.mem_mb
                    );
                    return Err(format!(
                        "the engine tool used more than {} MB of memory and was stopped",
                        self.mem_mb
                    ));
                }
                return Err(format!("the engine tool failed ({st})"));
            }
            std::fs::read(&o).map_err(|_| "the engine tool wrote no file".to_string())
        };
        let r = run();
        let _ = std::fs::remove_dir_all(&dir);
        r
    }
}

/// Reads a child's stderr to the end, keeping the first 2 KB (a full pipe would stall the tool).
pub(crate) fn drain_stderr<R: std::io::Read + Send + 'static>(
    r: Option<R>,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut keep = vec![];
        if let Some(mut r) = r {
            let _ = r.by_ref().take(2048).read_to_end(&mut keep);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        }
        keep
    })
}

/// Did a failed engine or diff tool hit the memory cap? Windows: the job's memory-limit message. Linux: a Rust tool whose allocation
/// RLIMIT_DATA refused prints this line and aborts (the converter's test, `convert/src/exec.rs`).
pub(crate) fn mem_refused(job: Option<&suite_oslimit::Contained>, stderr: &[u8]) -> bool {
    let e = String::from_utf8_lossy(stderr);
    job.is_some_and(|j| j.memory_limit_hit(None))
        || (e.contains("memory allocation of") && e.contains("failed"))
}

/// Engine processes allowed at once: each is a whole engine holding the document in memory.
const MAX_RUNNING: usize = 2;
static RUNNING: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// One of the [`MAX_RUNNING`] engine slots, freed on drop.
pub(crate) struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        RUNNING.1.notify_one();
    }
}

/// Waits up to `wait` for an engine slot; Err when none came free in time.
pub(crate) fn engine_slot(wait: std::time::Duration) -> Result<Slot, String> {
    let end = std::time::Instant::now() + wait;
    let mut n = RUNNING.0.lock().unwrap_or_else(|e| e.into_inner());
    while *n >= MAX_RUNNING {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err("the engine tool is busy".into());
        }
        n = RUNNING
            .1
            .wait_timeout(n, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    *n += 1;
    Ok(Slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    /// WP11 4.3: twelve final copies at once (rooms closing together) all get a slot in turn, never more than two run at once.
    #[test]
    fn a_burst_waits_for_a_slot_instead_of_being_refused() {
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static PEAK: AtomicUsize = AtomicUsize::new(0);
        let hs: Vec<_> = (0..12)
            .map(|_| {
                std::thread::spawn(|| {
                    let s = engine_slot(Duration::from_secs(30))?;
                    PEAK.fetch_max(NOW.fetch_add(1, SeqCst) + 1, SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    NOW.fetch_sub(1, SeqCst);
                    drop(s);
                    Ok::<_, String>(())
                })
            })
            .collect();
        let refused = hs
            .into_iter()
            .map(|h| h.join())
            .filter(|r| !matches!(r, Ok(Ok(()))))
            .count();
        assert_eq!((refused, PEAK.load(SeqCst) <= MAX_RUNNING), (0, true));
        // and the wait is bounded: with both slots held, a third is refused after its wait
        let (_a, _b) = (
            engine_slot(Duration::ZERO).unwrap(),
            engine_slot(Duration::ZERO).unwrap(),
        );
        assert!(engine_slot(Duration::from_millis(20)).is_err());
    }
}
