# P10 C3: co-edit notices are bounded in the client

Finding C3 (area C): an edit-level member could send notices at the rate limit and grow every other member's page without limit (one DOM item per notice, an ever-longer textarea, two Vecs in the wasm client), crashing the tab and losing unsent edits.

Fix (client only; the server already limits notice size and rate through the step and rate limits):
- `services/docserver/static/coedit.js` `told()`: each text is cut at 4096 chars (also when merged into the last item), at most 20 items are kept (the oldest is removed), and a `+N` line counts the removed ones. The count is a bare number, so no new catalog string.
- `domains/docs/crates/docs-coedit/src/client.rs` `keep_last`: `dropped` and `notices` keep the newest 64. Nothing in the product reads them (only the test harness counts them), so the cap loses nothing the user sees.

Test: `keep_last_tests` (10,000 pushes stay at 64, newest kept). Not tested end to end: a Playwright flood of 500 notices from a second session.
