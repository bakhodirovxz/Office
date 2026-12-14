# p9-coedit: CRDT (yrs) vs server-ordered steps with rebase (Phase 9 WP1, throwaway)

Question (docs/phase9/PLAN.md section 4): which merge model carries Docs co-editing, measured on the real engine. Not product
code; nothing here ships. The results, the decision rule and the numbers are in **`docs/phase9/spike-report.md`**.

## Layout (own Cargo workspace, excluded from the root one by `exclude = ["spikes"]`)

| Crate | What |
|---|---|
| `core` (`p9-core`) | S0: the step set (`step.rs`), capture by diffing the model before/after a command (`capture.rs`), deterministic apply through the `Document`/`Paragraph` primitives (`apply.rs`); candidate B: position mapping and the client rebase with inverses and mirror maps (`rebase.rs`), the sequencer protocol and client (`collab.rs`). |
| `crdt` (`p9-crdt`) | Candidate A: the model mirrored into a yrs 0.28.2 document both ways, the y-sync style relay and client. |
| `harness` (`p9-harness`) | The engine as the editor (real commands, seeded random editor, `editor.rs`), S0 property test and coverage (`s0.rs`), the discrete-event network simulation (`sim.rs`), the conflict suite (`suite.rs`), M3-M6 (`metrics.rs`), the real-time WebSocket client (`rt.rs`). |
| `server` (`p9-server`) | S1: one room over WebSocket (axum 0.8 `ws`), B's sequencer or A's relay, `GET /dump` for the M1 comparison. |
| `wasm` (`p9-wasm`) | M7 size probes (features `b`, `a`, none = base) and the Chromium M4 bench (`web/bench.html`, `web/run.mjs`). |

The engine and model come from `upstream/wordcraft` by path (unchanged; no carried patch was needed). `Cargo.lock` started as
a copy of `domains/docs/Cargo.lock`.

## Run (this PC)

```
export PATH="$HOME/.cargo/bin:/e/office-tools/bin:$PATH" CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_HTTP_CHECK_REVOKE=false
export CARGO_TARGET_DIR=E:/office-target/phase-9
cargo test --release -p p9-core                       # unit tests (rebase rules, Myers alignment)
cargo build --release -p p9-harness -p p9-server
p9-harness s0 --per-cmd 3                             # S0 property test + per-command coverage table
p9-harness fuzz b 10000 2026                          # M1 fast-forward (and `fuzz a ...`)
p9-harness suite b                                    # C1-C14 (and `suite a`)
p9-harness roundtrip <docx>                           # A: model -> Y -> model exact
p9-harness bench <uz108.docx>                         # M3-M6 native
scripts/rt-run.sh <a|b> 10 <text|table|comments> <port> <tag> 60 300   # one real-time 10-minute run (E:/office-target/phase-9/rt)
scripts/sizes.sh                                       # M7 (E:/office-target/phase-9/wasm): base, base+B, base+A, both
node web/run.mjs <wasm dir> <uz108.docx> <playwright module path>  # M4 in Chromium
cargo deny --manifest-path spikes/p9-coedit/Cargo.toml --workspace --exclude ... --config ci/deny/docs.toml check   # M9
```

The 108-page file is the synthetic Phase 2 one: `python scripts/translit/make-108.py --script latn --out uz108.docx`
(no corpus, no private file). Debug switches (native only): `P9_DEBUG_FAIL`, `P9_DEBUG_DROP`, `P9_DUMP=<dir>` with
`p9-harness case <file>`.
