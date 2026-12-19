#!/usr/bin/env bash
# Builds the harness for WebAssembly (pkg/node, pkg/web) and natively
# (README.md). Needs wasm-bindgen-cli at the version Cargo.toml pins.
set -euo pipefail
cd "$(dirname "$0")"
# WebAssembly's 128-bit SIMD, which every current browser and Node have:
# the PNG filters and the rasteriser's pipelines vectorise as they do
# natively, with the same bytes (tests/wasm/browser.mjs checks them), and
# a PPTX build takes about half the time without it (#1390).
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:--C target-feature=+simd128}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
cargo build --release --lib --target wasm32-unknown-unknown
cargo build --release --bin folio-wasm-native
wasm="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/folio_wasm_harness.wasm"
wasm-bindgen --target nodejs --out-dir pkg/node "$wasm"
wasm-bindgen --target web --out-dir pkg/web "$wasm"
