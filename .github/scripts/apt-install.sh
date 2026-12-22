#!/usr/bin/env bash
# Installs Ubuntu packages on a hosted runner: `apt-install.sh <package>...`.
#
# Now and then the runner's mirror trickles, 100 MB in twenty minutes, too
# fast for apt's own time-outs. So the packages are downloaded first, each
# attempt with a time limit: what one has fetched is kept for the next, and
# the later ones leave out the mirror on Azure, which the runners prefer.
# Only downloads are cut off, never dpkg.
set -euo pipefail

mirrors=/etc/apt/apt-mirrors.txt
for limit in 90 180 300; do
    if sudo timeout --kill-after=10 "$limit" apt-get update -q &&
        sudo timeout --kill-after=10 "$limit" \
            apt-get install -qy --no-install-recommends --download-only "$@"; then
        exec sudo apt-get install -qy --no-install-recommends --no-download "$@"
    fi
    echo "::warning::apt did not download the packages within $limit s"
    if [[ -f "$mirrors" ]] && grep -v azure "$mirrors" | grep -q '^[^#]'; then
        sudo sed -i '/azure/d' "$mirrors"
    fi
done
echo "::error::apt could not download: $*"
exit 1
