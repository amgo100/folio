#!/bin/sh
# Writes the next channel.toml (docs/release.md): its serial is one above the
# serial of the channel.toml published last, which it reads, so that it never
# goes down. For the first release, pass --first instead of the previous file.
# Usage: scripts/release/channel.sh <previous-channel.toml | --first> \
#            <security-fixes-from> <out-file>
set -eu
[ $# -eq 3 ] || {
    echo "usage: $0 <previous-channel.toml | --first> <security-fixes-from> <out-file>" >&2
    exit 2
}
tool="$(dirname "$0")/tool.sh"
if [ "$1" = "--first" ]; then
    exec "$tool" channel --first --security-fixes-from "$2" --out "$3"
fi
exec "$tool" channel --previous "$1" --security-fixes-from "$2" --out "$3"
