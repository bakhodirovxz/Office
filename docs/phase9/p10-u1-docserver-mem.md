# P10 U1, docserver path: OS memory limit on engine and diff tool processes

2026-12-21, branch `p9-cli-mem` (from `phase-9`). Closes the docserver half of U1 in
`docs/phase10/security/area-b-convert-supply.md`: the server ran `docs-cli coedit-apply` and `docs-diff`/`sheets-diff` with a
timeout only, so a hostile document could make the tool commit many GB.

- Every process the server starts is capped with `suite-oslimit` (path dependency, no new external crate): `limit_command`
  before `spawn` (Linux `RLIMIT_DATA`), `Contained::new` right after (Windows job, kill-on-close, commit limit), kept alive until
  the child ends. Two spawn sites: the headless apply (`coedit/headless.rs`, `CliApply::apply`) and the History compare
  (`history.rs`, `run_diff`). Nothing else in docserver spawns a tool.
- Config `engine_max_mem_mb`, default 6144 (the converter's largest class, Sheets, 6 GB; Docs 3 GB), range 256 to 65536; image env
  `DOCSERVER_ENGINE_MAX_MEM_MB` (`packaging/docserver/README.md`, `entrypoint.sh`).
- A hit is an ordinary tool failure with a clear log line ("the engine tool used more than N MB of memory and was stopped"). The
  headless apply returns its error, so the existing paths apply (deferred final file, 409 on a forced save, newest saved copy). A
  compare answers 422 `compare_failed`. Detection: Windows job memory message, Linux the Rust "memory allocation of ... failed" line
  on stderr (the converter's rule); the headless apply's stderr is now piped and drained (2 KB kept) instead of discarded.
- Test: `tests/history.rs` `a_tool_over_the_memory_cap_fails_as_an_engine_failure_and_the_server_stays_up` (fake tool asks for
  2 GB under a 512 MB cap; compare and `CliApply` both fail as memory failures, a later compare still works).
- Not covered: a tool that is not Rust and is refused memory in another way (stderr text differs) shows as a plain failure
  ("the engine tool failed"), still a failure, only the message is less specific. Windows job limit is per process commit.
