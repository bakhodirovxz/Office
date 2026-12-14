#!/bin/sh
# M7: build the probe three times (base, base+B, base+A) and once with both (the Chromium bench), each through
# wasm-bindgen and wasm-opt -Oz (Trunk's data-wasm-opt="z"), measured with the ci.sh sizes tool (brotli -q 11 --lgwin=24).
set -e
export PATH="$HOME/.cargo/bin:/e/office-tools/bin:$PATH" CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_HTTP_CHECK_REVOKE=false CARGO_TARGET_DIR=E:/office-target/phase-9 TMP=E:/office-target/tmp TEMP=E:/office-target/tmp
cd /e/office-wt/phase-9/spikes/p9-coedit
out=/e/office-target/phase-9/wasm
for v in base b a both; do
  case $v in base) f="--no-default-features";; b) f="--no-default-features --features b";; a) f="--no-default-features --features a";; both) f="";; esac
  cargo build -q --release --target wasm32-unknown-unknown -p p9-wasm $f
  rm -rf $out/$v; mkdir -p $out/$v
  wasm-bindgen --target web --out-dir $out/$v E:/office-target/phase-9/wasm32-unknown-unknown/release/p9_wasm.wasm
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals $out/$v/p9_wasm_bg.wasm -o $out/$v/p9_wasm_bg.wasm
  raw=$(wc -c < $out/$v/p9_wasm_bg.wasm | tr -d ' ')
  br=$(brotli -q 11 --lgwin=24 -c $out/$v/p9_wasm_bg.wasm | wc -c | tr -d ' ')
  gz=$(gzip -9 -c $out/$v/p9_wasm_bg.wasm | wc -c | tr -d ' ')
  jsbr=$(brotli -q 11 --lgwin=24 -c $out/$v/p9_wasm.js | wc -c | tr -d ' ')
  echo "$v raw=$raw gzip=$gz brotli=$br js_brotli=$jsbr"
done
