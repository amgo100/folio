#!/bin/sh
# Runs `folio-release`, the release tool (crates/folio-release), built from
# this checkout with the locked dependencies. docs/release.md says when to
# run each command; `scripts/release/tool.sh --help` lists them.
# Usage: scripts/release/tool.sh <command> [arguments]
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
exec cargo run --quiet --locked --release --manifest-path "$root/Cargo.toml" \
    -p folio-release -- "$@"
