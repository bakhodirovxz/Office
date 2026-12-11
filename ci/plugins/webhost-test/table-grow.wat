;; A table without a maximum (gate review 2026-12, W1): `call` would grow it by 10 million entries a time until the page runs out of
;; memory. worker.js refuses the module before compile ("table without a small maximum"). table-grow.wasm is written by table-grow.mjs.
(module
  (import "env" "memory" (memory 1))
  (table 0 funcref)
  (func (export "api_version") (result i32) (i32.const 1))
  (func (export "alloc") (param i32) (result i32) (i32.const 0))
  (func (export "free") (param i32 i32))
  (func (export "call") (param i32 i32) (result i64)
    (drop (table.grow 0 (ref.null func) (i32.const 10000000)))
    (i64.const 0)))
