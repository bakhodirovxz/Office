# Phase 10 security review, area A: fixes A2, A4, A5 (branch `p5-sec-a`, from phase-5)

Findings: `docs/phase10/security/area-a-server.md` (on `phase-10`). The code of all three exists since Phase 5
(`ensure_document` 3fb378a6, the history compare dfe7b512, the listener 7bfe0564), so the fixes go on a branch from `phase-5` and are
merged forward. A1, A3 and A6 are in the co-edit code (phase 9) and are not here.

## A2 (Medium): the first `GET /document` of a session is single-flight

`services/docserver/src/sessions.rs`: `ensure_document` takes a per-session lock (`FETCHING`) first, then `fetch_first` re-reads the
record: a caller that waited finds version 1 already stored and returns. A server-wide semaphore (`FETCH_SLOTS`, `MAX_FETCHES` = 8)
bounds the provider fetches in flight; a caller that gets no slot in 60 s answers 502. A failed fetch is retried by the next waiter in
turn, never in parallel. The wrong "harmless" comment is replaced. Test: `tests/outbound.rs`
`parallel_first_reads_of_a_session_make_one_fetch_and_one_version` (10 parallel reads: 1 provider hit, 1 version).

## A4 (Low): request body deadline

`services/convert-api/src/tls.rs`: the listener (used by docserver and suite-serve) wraps every request body (`limit_body`). The body
may take `body_grace` (60 s) plus one second per `body_min_rate` (8 KiB) bytes received so far, i.e. a minimum rate of 8 KiB/s
(64 kbit/s, the slowest mobile data) after a 60 s start; a slower body is cut (the handler sees a read error, the connection ends). The
first value, 64 KiB/s after 30 s, was lowered on review so slow phone links keep working; a trickle of 1 B / 20 s is cut at 60 s instead
of living to `max_age` (70 min), which still bounds the whole connection. The head timeout (10 s) already existed. The converter's own `upload_timeout_s` is unchanged and still applies inside the route. No new dependency (no tower-http
timeout feature: its layer is an idle timeout and does not stop a slow drip). Test: `convert-api/tests/hardening.rs`
`a_trickled_request_body_is_cut_at_the_body_deadline`.

## A5 (Low): history compare slot cap and disk floor

`services/docserver/src/history.rs` `compare`: at most `MAX_COMPARES` (2) diff runs at once, server-wide (`COMPARE_SLOTS`); a request
waits up to `diff_timeout_s` for a slot, then 503 `busy`. Before the two plaintext copies are written, `ds.room(.., len a + len b,
false)` applies the `min_free_mb` floor (507 `disk_low`, nothing written). Test: `tests/history.rs`
`compare_honours_the_disk_floor_and_the_slot_cap`.
