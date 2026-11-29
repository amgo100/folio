#!/bin/sh
# Builds the macOS (Apple Silicon) binary of a release, on the maintainer's
# Mac (docs/release.md). Needs Rust from rustup with the target:
#   rustup target add aarch64-apple-darwin
# Prints the SHA-256 of the binary.
# Usage: scripts/release/build-macos.sh [--allow-dirty] <version> [out-dir]
#   out-dir defaults to target/release-dist/v<version>
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
dirty=""
if [ "${1:-}" = "--allow-dirty" ]; then dirty=--allow-dirty; shift; fi
[ $# -ge 1 ] || { echo "usage: $0 [--allow-dirty] <version> [out-dir]" >&2; exit 2; }
version=$1
out=${2:-$root/target/release-dist/v$version}
if [ "$(uname -s)" != Darwin ]; then
    echo "build the macOS binary on a Mac" >&2
    exit 1
fi
exec "$root/scripts/release/build.sh" $dirty "$version" "$out" aarch64-apple-darwin
