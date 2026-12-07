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
artifacts=$(mktemp)
trap 'rm -f "$artifacts"' EXIT
cargo test --workspace --all-targets --all-features --locked --no-run \
    --message-format=json-render-diagnostics >"$artifacts"

# Executables in deps/ that this build did not report are test and binary
# executables of earlier builds, whose hashes edits and merges changed:
# about 130 MB each, never used again. Remove them, so that repeated gates
# do not fill the disk. A binary that cargo copies out of deps/ is a hard
# link, so it is kept by its inode.
step "remove stale test executables"
deps="${CARGO_TARGET_DIR:-target}/debug/deps"
keep=$(grep -o '"executable":"[^"]*"' "$artifacts" | sed 's/^"executable":"//; s/"$//' \
    | while IFS= read -r exe; do stat -c %i "$exe" 2>/dev/null || true; done | sort -u)
# With nothing to keep, something went wrong: remove nothing.
if [[ -d "$deps" && -n "$keep" ]]; then
    removed=0
    while IFS= read -r -d '' file; do
        if ! grep -qx "$(stat -c %i "$file")" <<<"$keep"; then
            rm -f "$file"
            removed=$((removed + 1))
        fi
    done < <(find "$deps" -maxdepth 1 -type f -perm -u+x ! -name '*.*' -print0)
    echo "removed $removed stale executables"
fi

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
