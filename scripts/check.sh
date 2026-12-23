#!/usr/bin/env bash
# Runs every check a change must pass before it is pushed, cheapest first,
# so that a failure in a quick step shows within minutes: rustfmt, the
# TypeScript packages and Folio Studio, cargo-deny for both workspaces,
# clippy, then the build and the tests (including the dependency-direction
# check, golden files, fuzz regressions and Studio in Electron), rustdoc,
# the WebAssembly build of folio-render and folio-runtime, the WebAssembly
# check of folio, the compiler's WebAssembly module run in Chromium and the
# MSRV check.
#
# Usage: scripts/check.sh [--full] [--fast] [--only <part>]
#   (none)  the per-PR gate: every test, with the corpus-wide tests in
#           their lighter per-PR form (tests/README.md, "What runs when")
#   --full  every test in full (FOLIO_TEST_FULL=1): run on main in each
#           epic's profiling pass and at each milestone's close
#   --fast  skip cargo-deny and the MSRV check, while iterating
#   --only <part>
#           one part of the gate, as the jobs of hosted CI run it
#           (.github/workflows/ci.yml): `format` (rustfmt and cargo-deny),
#           `lint` (clippy and rustdoc), `test` (the TypeScript packages
#           and Folio Studio, the build and every test), `wasm` (the
#           WebAssembly builds and the module in Chromium) or `msrv`.
#           Together the parts are the whole gate.
#
# The build step and the test step share one set of artifacts: `cargo test
# --no-run --all-targets` builds every target in the profiles `cargo test`
# runs them in, so no test executable is built twice.
set -euo pipefail
cd "$(dirname "$0")/.."

fast=false
full=false
only=
usage="usage: scripts/check.sh [--full] [--fast] [--only format|lint|test|wasm|msrv]"
while (($#)); do
    case "$1" in
        --fast) fast=true ;;
        --full) full=true ;;
        --only)
            case "${2:-}" in
                format | lint | test | wasm | msrv) only=$2 ;;
                *) echo "--only takes a part of the gate ($usage)" >&2; exit 2 ;;
            esac
            shift ;;
        *) echo "unknown option $1 ($usage)" >&2; exit 2 ;;
    esac
    shift
done
if $fast && [[ -n "$only" ]]; then echo "--fast and --only exclude each other ($usage)" >&2; exit 2; fi

# Whether this run includes the part `$1`: every part without --only.
part() { [[ -z "$only" || "$only" == "$1" ]]; }

# Keep in step with `rust-version` in Cargo.toml.
msrv=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
if [[ -z "$msrv" ]]; then echo "could not read rust-version from Cargo.toml" >&2; exit 1; fi

# The npm workspace, installed again only when the lockfile changed.
npm_install() {
    local installed=node_modules/.package-lock.json
    if [[ ! -f "$installed" || package-lock.json -nt "$installed" ]]; then
        npm ci --ignore-scripts --no-audit --no-fund
    fi
}

step() { printf '\n==> %s\n' "$*"; }

# Check the tools before the first step, so that a missing one fails now
# rather than after the build.
if ! $fast && part format; then
    if ! cargo deny --version >/dev/null 2>&1; then
        echo "cargo-deny is not installed: cargo install cargo-deny --locked" >&2
        exit 1
    fi
fi
if ! $fast && part msrv; then
    if ! rustup run "$msrv" rustc --version >/dev/null 2>&1; then
        echo "Rust $msrv is not installed: rustup toolchain install $msrv --profile minimal" >&2
        exit 1
    fi
fi
if { part test || part wasm; } && { ! node --version >/dev/null 2>&1 || ! npm --version >/dev/null 2>&1; }; then
    echo "Node.js is not installed: install Node.js 22 or later, with npm" >&2
    exit 1
fi
if part wasm; then
    if ! rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown; then
        echo "the wasm32 target is not installed: rustup target add wasm32-unknown-unknown" >&2
        exit 1
    fi
    # The version crates/folio-wasm/Cargo.toml pins.
    wasm_bindgen=$(sed -n 's/^wasm-bindgen = "=\(.*\)"/\1/p' crates/folio-wasm/Cargo.toml)
    if [[ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $wasm_bindgen" ]]; then
        echo "wasm-bindgen-cli $wasm_bindgen is not installed: cargo install wasm-bindgen-cli --version $wasm_bindgen --locked" >&2
        exit 1
    fi
fi

if part format; then
    step "rustfmt"
    cargo fmt --all --check
fi

if part test; then
    # The TypeScript packages (packages/) and Folio Studio (studio/), an npm
    # workspace: each one's `check` script type-checks it with the TypeScript
    # the lockfile pins and runs its tests with `node --test`; @folio/viewer's
    # also checks that the bundle the preview serves is what its sources make,
    # and Studio's builds the app the smoke test runs.
    step "TypeScript packages and Folio Studio"
    npm_install
    npm run --silent check
    # Electron's binary, which `npm ci --ignore-scripts` leaves out, for Folio
    # Studio's smoke test in the test step (crates/folio-node/tests/it/studio.rs):
    # downloaded once into Electron's cache. Without it, that test is skipped.
    # Hosted CI fails instead, so that a job never passes without it.
    if ! node -e "require('electron')" >/dev/null 2>&1; then
        if ! node node_modules/electron/install.js; then
            if [[ -n "${CI:-}" ]]; then echo "Electron could not be installed" >&2; exit 1; fi
            echo "Electron could not be installed: Studio's smoke test will be skipped" >&2
        fi
    fi
fi

if part format; then
    if $fast; then
        step "skipped cargo-deny (--fast)"
    else
        step "cargo-deny"
        cargo deny check

        step "cargo-deny (fuzz workspace)"
        cargo deny --manifest-path fuzz/Cargo.toml check
        step "cargo-deny (folio-wasm workspace)"
        cargo deny --manifest-path crates/folio-wasm/Cargo.toml check
        step "cargo-deny (the crates copied into third_party/)"
        scripts/third-party-advisories.sh
    fi
fi

if part lint; then
    step "clippy"
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
fi

if part test; then
    # Every target, benchmarks and examples included, in the profiles the test
    # step uses, so the test step builds nothing more.
    step "build"
    artifacts=$(mktemp)
    started=$(mktemp)  # its time stamp marks when the build started
    trap 'rm -f "$artifacts" "$started"' EXIT
    cargo test --workspace --all-targets --all-features --locked --no-run \
        --message-format=json-render-diagnostics >"$artifacts"

    # Test executables of earlier builds, whose hashes edits and merges
    # changed, are never used again and take about 130 MB each. Remove an
    # executable in deps/ only when this build reported an executable of the
    # same name with another hash, and it was not written since this gate
    # started; a binary that cargo copies out of deps/ is a hard link, so it is
    # kept by its inode. Executables of other names (another tool's, another
    # worktree's) are left alone.
    step "remove stale test executables"
    deps="${CARGO_TARGET_DIR:-target}/debug/deps"
    reported=$(grep -o '"executable":"[^"]*"' "$artifacts" | sed 's/^"executable":"//; s/"$//' || true)
    keep=$(while IFS= read -r exe; do [[ -n "$exe" ]] && stat -c %i "$exe" 2>/dev/null; done <<<"$reported" | sort -u || true)
    names=$(while IFS= read -r exe; do [[ -n "$exe" ]] && basename "${exe%-*}"; done <<<"$reported" | sort -u || true)
    # With nothing reported, something went wrong: remove nothing.
    if [[ -d "$deps" && -n "$keep" ]]; then
        removed=0
        while IFS= read -r -d '' file; do
            name=$(basename "${file%-*}")
            if grep -qxF "$name" <<<"$names" && ! grep -qx "$(stat -c %i "$file")" <<<"$keep"; then
                rm -f "$file"
                removed=$((removed + 1))
            fi
        done < <(find "$deps" -maxdepth 1 -type f -perm -u+x ! -name '*.*' ! -newer "$started" -print0)
        echo "removed $removed stale executables"
    fi

    if $full; then
        step "test (full)"
        FOLIO_TEST_FULL=1 cargo test --workspace --all-features --locked
    else
        step "test"
        cargo test --workspace --all-features --locked
    fi
fi

if part lint; then
    step "rustdoc"
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked
fi

if part wasm; then
    # folio-render and folio-runtime must stay free of threads, tokio and the
    # file system, so that they compile to WebAssembly (SPEC §2.2, §16.1).
    step "wasm32 build of folio-render and folio-runtime"
    cargo build -p folio-render -p folio-runtime --target wasm32-unknown-unknown --locked

    # The whole compiler runs in WebAssembly too, on one thread, with a clock
    # the host passes in (#1390, SPEC §16.1; tests/wasm runs it).
    step "wasm32 check of folio"
    cargo check -p folio --target wasm32-unknown-unknown --locked

    # The compiler as a WebAssembly module in the project shape of
    # @folio/client (crates/folio-wasm, a workspace of its own), opened in a
    # Web Worker in headless Chromium through `openWorker`: every build of the
    # acceptance lesson and of the figures corpus must match the native
    # digests, and the lesson's deck must step (tests/wasm/browser.mjs, which
    # skips where Playwright is missing; #1390).
    # @folio/client's dist/ is what the TypeScript step built, or built here
    # when this part runs alone.
    step "WebAssembly module in Chromium"
    if [[ "$only" == wasm ]]; then
        npm_install
        npm run --silent build -w @folio/client
    fi
    cargo fmt --manifest-path crates/folio-wasm/Cargo.toml --check
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/folio-wasm" \
        CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-C target-feature=+simd128" \
        cargo clippy --manifest-path crates/folio-wasm/Cargo.toml --target wasm32-unknown-unknown \
        --locked -- -D warnings
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/folio-wasm" crates/folio-wasm/build.sh
    node tests/wasm/browser.mjs crates/folio-wasm/pkg packages/client/dist
fi

if $fast; then
    # Not "all checks passed": a push needs the gate without --fast.
    step "fast checks passed (cargo-deny and MSRV skipped)"
    exit 0
fi

if part msrv; then
    step "MSRV $msrv"
    cargo "+$msrv" check --workspace --all-targets --all-features --locked
fi

if [[ -n "$only" ]]; then
    # Not "all checks passed": this was one part of the gate.
    step "$only checks passed"
    exit 0
fi

step "all checks passed"
