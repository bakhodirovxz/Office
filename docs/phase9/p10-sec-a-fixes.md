# Phase 10 WP9 area A: fixes in the Phase 9 co-edit code (branch `p9-sec-a`)

Source: `docs/phase10/security/area-a-server.md` (on `phase-10`). Status of the three findings that sit in Phase 9 code.

| Id | Sev. | Status | Fix | Test |
|---|---|---|---|---|
| A1 | Medium | Fixed | One engine run per room at a time and the last file reused at the same head (`Room::built`, `coedit/mod.rs` `coedit_headless_file`; compaction takes the same lock); version cap and disk floor checked before the engine runs (`api.rs` save). | `a_save_flood_in_one_room_runs_the_engine_once_per_head` (`tests/coedit.rs`) |
| A3 | Medium | Fixed | `POST /ds/session/{sid}/steps` takes the body as a stream, authorizes first, then reads at most `max_step_bytes + 4096` (413 beyond) (`coedit/live.rs` `poll_post`). | `the_steps_body_is_read_after_its_token_and_capped` |
| A6 | Low | Fixed | `data_dir/tmp/coedit-*` removed at start (`history.rs` `sweep_engine_leftovers`, called in `config.rs` next to the compare sweep). | `engine_scratch_folders_a_crash_left_behind_are_removed_at_start` (`tests/history.rs`) |

Limits: the per-room lock bounds one room to one engine run for saves, final files and compaction, so a single flooding room holds at
most one of the two slots; two rooms flooding with real new steps each can still hold both (that needs real edits at a new head each
time). The reused file is kept in memory per room (one document per open room). A stale `coedit-*` folder of a run still going in
another process on the same data dir would also be removed (one server per data dir).
