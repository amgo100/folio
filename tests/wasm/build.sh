#!/usr/bin/env bash
# Builds the harness for WebAssembly (pkg/node, pkg/web) and natively
# (README.md). Needs wasm-bindgen-cli at the version Cargo.toml pins.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
cargo build --release --lib --target wasm32-unknown-unknown
cargo build --release --bin folio-wasm-native
wasm="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/folio_wasm_harness.wasm"
wasm-bindgen --target nodejs --out-dir pkg/node "$wasm"
wasm-bindgen --target web --out-dir pkg/web "$wasm"
