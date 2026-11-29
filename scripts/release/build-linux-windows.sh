#!/bin/sh
# Builds the Linux (x86-64) and Windows (x86-64) binaries of a release, in a
# cloud session (docs/release.md). Windows is cross-compiled, which needs the
# MinGW-w64 linker and the Rust target:
#   apt-get update && apt-get install -y mingw-w64
#   rustup target add x86_64-pc-windows-gnu
# Prints the SHA-256 of each binary.
# Usage: scripts/release/build-linux-windows.sh [--allow-dirty] <version> [out-dir]
#   out-dir defaults to target/release-dist/v<version>
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
dirty=""
if [ "${1:-}" = "--allow-dirty" ]; then dirty=--allow-dirty; shift; fi
[ $# -ge 1 ] || { echo "usage: $0 [--allow-dirty] <version> [out-dir]" >&2; exit 2; }
version=$1
out=${2:-$root/target/release-dist/v$version}
if [ "$(uname -s)" != Linux ]; then
    echo "build the Linux and Windows binaries on Linux" >&2
    exit 1
fi
if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
    echo "the MinGW-w64 linker is missing: apt-get update && apt-get install -y mingw-w64" >&2
    exit 1
fi
"$root/scripts/release/build.sh" $dirty "$version" "$out" \
    x86_64-unknown-linux-gnu x86_64-pc-windows-gnu
# The Linux binary links the system's glibc, so it needs at least the newest
# glibc symbol version it uses; CHANGELOG.md's known limitations name it.
if command -v objdump >/dev/null 2>&1; then
    floor=$(objdump -T "$out/folio-x86_64-linux" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
    echo "the Linux binary needs ${floor#GLIBC_} or newer of glibc"
fi
