#!/bin/sh
# Signs a release (docs/release.md): writes the .sig of channel.toml and of
# each folio-* binary in a release directory, as `folio toolchain install`
# verifies them, checks each signature, and writes SHA256SUMS. The private
# key is read from the file given, never from the environment. Extra flags go
# to `folio-release sign`: --allow-untrusted-key for a rehearsal with a key
# that RELEASE_KEYS does not hold.
# Usage: scripts/release/sign.sh <private-key-file> <version> <release-dir> [flags]
set -eu
[ $# -ge 3 ] || { echo "usage: $0 <private-key-file> <version> <release-dir> [flags]" >&2; exit 2; }
key=$1 version=$2 dir=$3
shift 3
tool="$(dirname "$0")/tool.sh"
[ -f "$dir/channel.toml" ] || { echo "$dir has no channel.toml" >&2; exit 1; }

# The flags, then the release files.
set -- "$@" "$dir/channel.toml"
binaries=0
for f in "$dir"/folio-*; do
    case "$f" in *.sig | *.tmp) continue ;; esac
    [ -f "$f" ] || continue
    set -- "$@" "$f"
    binaries=$((binaries + 1))
done
[ "$binaries" -gt 0 ] || { echo "$dir has no folio-* binary" >&2; exit 1; }
"$tool" sign --key "$key" --version "$version" "$@"

# Every flag starts with `-`; every release file is in "$dir".
for arg in "$@"; do
    shift
    case "$arg" in -*) ;; *) set -- "$@" "$arg" ;; esac
done
"$tool" hash "$@" > "$dir/SHA256SUMS"
echo "SHA-256 of the release files, also in $dir/SHA256SUMS:"
cat "$dir/SHA256SUMS"
