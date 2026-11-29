#!/bin/sh
# Writes the next channel.toml (docs/release.md): its serial is one above the
# serial of the channel.toml published last, which it reads, so that it never
# goes down. For the first release, pass --first instead of the previous file.
# It also downloads what the release channel publishes, writes nothing when
# it cannot, and refuses --first when the channel has a channel.toml (or the
# checkout comes after 0.1.0), and a previous file older than the published one.
# Extra flags go to `folio-release channel`: --channel-url <url> checks
# another channel (a file:// URL for a rehearsal).
# Usage: scripts/release/channel.sh <previous-channel.toml | --first> \
#            <security-fixes-from> <out-file> [flags]
set -eu
[ $# -ge 3 ] || {
    echo "usage: $0 <previous-channel.toml | --first> <security-fixes-from> <out-file> [flags]" >&2
    exit 2
}
tool="$(dirname "$0")/tool.sh"
previous=$1 floor=$2 out=$3
shift 3
if [ "$previous" = "--first" ]; then
    exec "$tool" channel --first --security-fixes-from "$floor" --out "$out" "$@"
fi
exec "$tool" channel --previous "$previous" --security-fixes-from "$floor" --out "$out" "$@"
