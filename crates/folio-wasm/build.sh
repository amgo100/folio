#!/usr/bin/env bash
# Builds the module for the browser: `pkg/` beside this script (or under
# $FOLIO_WASM_PKG) holds `folio_wasm.js`, its glue for `--target web`, and
# `folio_wasm_bg.wasm`. Needs wasm-bindgen-cli at the version Cargo.toml
# pins (README.md).
set -euo pipefail
cd "$(dirname "$0")"
# WebAssembly's 128-bit SIMD, which every current browser and Node have:
# the PNG filters and the rasteriser's pipelines vectorise as they do
# natively, with the same bytes (tests/wasm/browser.mjs checks them), and
# a PPTX build takes about half the time without it (#1390).
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:--C target-feature=+simd128}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-../../target/folio-wasm}"
pkg="${FOLIO_WASM_PKG:-pkg}"
# FOLIO_WASM_FEATURES: Cargo's feature flags, such as
# `--no-default-features --features spell` for a module without citations
# (Cargo.toml's [features]).
# shellcheck disable=SC2086
cargo build --release --locked --target wasm32-unknown-unknown ${FOLIO_WASM_FEATURES:-}
wasm-bindgen --target web --out-dir "$pkg" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/folio_wasm.wasm"
