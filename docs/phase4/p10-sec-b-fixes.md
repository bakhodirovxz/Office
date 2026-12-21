# Phase 10 security review, area B: converter fixes (on phase-4)

Findings B1-B7 and U3 of `docs/phase10/security/area-b-convert-supply.md` (phase-10 worktree).

| Id | Fix | Where |
|----|-----|-------|
| B1 | `rtf_headers_with_text` is one pass with a stack of open groups (was a rescan to the end per `{\header`, 1 MB = 80 s) | `services/convert/src/scan.rs` |
| B2 | Kept header/footer/document bytes are capped at 64 MiB per file (`KEPT_CAP`); past it a part counts as "has every feature", its bytes are dropped | `scan.rs` `scan_with` |
| B3 | `scan_with(path, budget, Deadline)`: checked per inflate chunk and every 64 KB of RTF. The API gives one deadline (`PRECHECK_TIMEOUT_S` = 120 s, at most `job_timeout_s`) to the whole upload check and moves the CPU slot into the blocking task, so a dropped request or DELETE frees the slot only when the scan has returned | `routes.rs` `precheck`, `~1000` |
| B4 | New crate `services/suite-oslimit` (the only other unsafe-bearing crate besides `suite-winsec`, same pattern: `deny` plus one `allow` module). Windows: Job Object with `KILL_ON_JOB_CLOSE` and `PROCESS_MEMORY` = the class memory cap (`--max-mem`); `limit_command` sets Linux `RLIMIT_DATA` in `pre_exec`. The 100 ms sampler stays. A tool that dies after the OS refused its allocation is reported as exit 5 (the job's limit-violation record, Windows) | `exec.rs run_tool`, `suite-oslimit` |
| B5 | `max_output_mb` (default 2048; `--max-output-mb`, API config `max_output_mb`): growth of the job directory (plus a stdout file) is sampled every 500 ms; over it the step is stopped with exit 9 | `exec.rs`, `convert-api/config.rs` |
| B6 | pdf2docx sidecar: socket timeout for headers (15 s), body read in chunks with an idle limit (`READ_IDLE_S`, 15) and a total limit (`BODY_TIMEOUT_S`, 120); the slot is freed when the peer stalls | `sidecars/pdf2docx/server.py` |
| B7 | `sidecars/pdf2docx/compose.yaml`: production recipe, sidecar only on an `internal: true` network, no relay, no published port, built by the operator; `run.sh` marked dev only | `sidecars/pdf2docx/` |
| U3 | Every generated `pdf-cli run` script starts with `{"tool":"js_enabled","args":{"enabled":false}}` (`plan::js_off()`): native pdf to docx, page render, text guard grid probe, XDFU pdf stamp and strip. Direct CLI calls (`info`, `text`, `render`) cannot take it; that needs the upstream CLI patch (other agent) | `plan.rs`, `job.rs`, `xdfu.rs` |

Not done: Windows exit-5 mapping uses the job completion port (message 9). Linux paths (`RLIMIT_DATA`, exit-5 mapping on Linux) are written but not run on this Windows machine. On Linux a refused allocation shows as an abort (exit 6) unless the sampler saw it first.
Reuse by the document server: depend on `suite-oslimit` (path crate in the services workspace; copy or add it to the other workspace), call `limit_command(&mut cmd, mb)` before `spawn` and keep `Contained::new(&child, mb)` alive until the child exits.
