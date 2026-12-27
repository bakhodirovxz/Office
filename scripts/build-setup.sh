#!/usr/bin/env bash
# One setup EXE (services/setup) around a finished MSI, for people who install by hand; IT uses the MSI itself. Installs and signs nothing.
#   scripts/build-setup.sh <out.exe> <product name> <X.Y.Z> <x64.msi> [arm64.msi]
# Sign the MSI before (it is embedded as it is) and the EXE after (scripts/sign.ps1).
set -euo pipefail
[ $# -ge 4 ] && [ $# -le 5 ] || { sed -n 2,4p "$0" >&2; exit 2; }
out=$1; for f in "${@:4}"; do [ -s "$f" ] || { echo "no such package: $f" >&2; exit 1; }; done
export SETUP_NAME="$2" SETUP_VERSION="$3" SETUP_MSI="$(cygpath -am "$4")" SETUP_MSI_ARM64="${5:+$(cygpath -am "$5")}" SUITE_REQUIRE_WINRES=1
cd "$(dirname "$0")/.."
t=x86_64-pc-windows-msvc; ch=$(cygpath -w "${CARGO_HOME:-$HOME/.cargo}"); rp=$(cygpath -w "$PWD")
# the C runtime is linked in: the EXE stands alone (as suite_machine_ca, scripts/build.sh, whose target dir and flags these are)
export RUSTUP_TOOLCHAIN=stable-$t CARGO_TARGET_DIR="${OFFICE_TARGET:-E:/office-target/p1}/msvc/machine-ca"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="--remap-path-prefix=$ch=/cargo --remap-path-prefix=$rp=/src -C target-feature=+crt-static"
cargo build --locked -j 4 --release --target $t --manifest-path services/Cargo.toml -p suite-setup
mkdir -p "$(dirname "$out")"; cp "$CARGO_TARGET_DIR/$t/release/suite-setup.exe" "$out"
echo "built $out ($(( $(stat -c %s "$out") / 1024 )) KB) sha256 $(sha256sum < "$out" | cut -c1-64)"
