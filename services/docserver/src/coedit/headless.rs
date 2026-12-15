//! The headless apply (PLAN phase 9, 6.4): the last editor left without handing over a copy that holds the whole log (a crash, a killed
//! tab), so the server builds the file from the room's snapshot and steps with the engine's CLI, as a subprocess with a deadline (the
//! converter's pattern; the server links no engine).
//!
//! The command is `<cli> coedit-apply <base-file> <steps.jsonl> -o <out-file>`: one `steps` payload per line, in log order. `docs-cli
//! coedit-apply` is stream A's (docs/phase9/steps.md); without it (`coedit_cli` unset) the server falls back to the newest snapshot,
//! saying so in the audit log, and makes no snapshots (the log is never compacted). The same tool builds the room's snapshots: a
//! `.json` output is a model snapshot (`docs_coedit::snapshot`).
use serde_json::value::RawValue;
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
        // at most two at a time: each is a whole engine process holding the document in memory
        static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        struct Slot;
        impl Drop for Slot {
            fn drop(&mut self) {
                RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        if RUNNING.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 2 {
            RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            return Err("the engine tool is busy".into());
        }
        let _slot = Slot;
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
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = cmd
                .spawn()
                .map_err(|_| "the engine tool could not be started".to_string())?;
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
                return Err(format!("the engine tool failed ({st})"));
            }
            std::fs::read(&o).map_err(|_| "the engine tool wrote no file".to_string())
        };
        let r = run();
        let _ = std::fs::remove_dir_all(&dir);
        r
    }
}
