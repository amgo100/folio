#!/bin/sh
# Makes the release key (docs/release.md, step 1): writes the private half to
# a new file, which must be outside every repository, and prints the public
# half in the form that `RELEASE_KEYS` in crates/folio/src/toolchain.rs takes.
# It never overwrites a file.
# Usage: scripts/release/keygen.sh <private-key-file>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <private-key-file>" >&2; exit 2; }
exec "$(dirname "$0")/tool.sh" keygen "$1"
