#!/usr/bin/env bash
# Runs every check a change must pass before it is pushed, cheapest first,
# so that a failure in a quick step shows within minutes: rustfmt,
# cargo-deny for both workspaces, clippy, then the build and the tests
# (including the dependency-direction check, golden files and fuzz
# regressions), rustdoc, the WebAssembly build of folio-render and the
# MSRV check.
#
# Usage: scripts/check.sh [--full] [--fast]
#   (none)  the per-PR gate: every test, with the corpus-wide tests in
#           their lighter per-PR form (tests/README.md, "What runs when")
#   --full  every test in full (FOLIO_TEST_FULL=1): run on main in each
#           epic's profiling pass and at each milestone's close
#   --fast  skip cargo-deny and the MSRV check, while iterating
#
# The build step and the test step share one set of artifacts: `cargo test
# --no-run --all-targets` builds every target in the profiles `cargo test`
# runs them in, so no test executable is built twice.
set -euo pipefail
cd "$(dirname "$0")/.."

fast=false
full=false
for arg in "$@"; do
    case "$arg" in
        --fast) fast=true ;;
        --full) full=true ;;
        *) echo "unknown option $arg (usage: scripts/check.sh [--full] [--fast])" >&2; exit 2 ;;
    esac
done

# Keep in step with `rust-version` in Cargo.toml.
msrv=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
if [[ -z "$msrv" ]]; then echo "could not read rust-version from Cargo.toml" >&2; exit 1; fi

step() { printf '\n==> %s\n' "$*"; }

# Check the tools before the first step, so that a missing one fails now
# rather than after the build.
if ! $fast; then
    if ! cargo deny --version >/dev/null 2>&1; then
        echo "cargo-deny is not installed: cargo install cargo-deny --locked" >&2
        exit 1
    fi
    if ! rustup run "$msrv" rustc --version >/dev/null 2>&1; then
        echo "Rust $msrv is not installed: rustup toolchain install $msrv --profile minimal" >&2
        exit 1
    fi
fi
if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
    echo "the wasm32 target is not installed: rustup target add wasm32-unknown-unknown" >&2
    exit 1
fi

step "rustfmt"
cargo fmt --all --check

if $fast; then
    step "skipped cargo-deny (--fast)"
else
    step "cargo-deny"
    cargo deny check

    step "cargo-deny (fuzz workspace)"
    cargo deny --manifest-path fuzz/Cargo.toml check
fi

step "clippy"
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Every target, benchmarks and examples included, in the profiles the test
# step uses, so the test step builds nothing more.
step "build"
cargo test --workspace --all-targets --all-features --locked --no-run

if $full; then
    step "test (full)"
    FOLIO_TEST_FULL=1 cargo test --workspace --all-features --locked
else
    step "test"
    cargo test --workspace --all-features --locked
fi

step "rustdoc"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked

# folio-render must stay free of threads, tokio and the file system, so
# that it compiles to WebAssembly (SPEC §2.2, §16.1).
step "wasm32 build of folio-render"
cargo build -p folio-render --target wasm32-unknown-unknown --locked

if $fast; then
    # Not "all checks passed": a push needs the gate without --fast.
    step "fast checks passed (cargo-deny and MSRV skipped)"
    exit 0
fi

step "MSRV $msrv"
cargo "+$msrv" check --workspace --all-targets --all-features --locked

step "all checks passed"
