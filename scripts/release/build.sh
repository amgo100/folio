#!/bin/sh
# Builds the release binaries of `folio` for some targets into a release
# directory, with LICENSE, NOTICE and each target's third-party licences, and
# prints the SHA-256 of each binary. build-linux-windows.sh and
# build-macos.sh call it; docs/release.md says when.
#
# The build is `cargo build --release --locked` from a clean checkout of the
# version's commit, in a target directory of its own. Paths into the
# checkout and into Cargo's home are remapped, so that the binaries do not
# carry the builder's directories (or user name).
#
# Usage: scripts/release/build.sh [--allow-dirty] <version> <out-dir> <target>...
#   --allow-dirty  build from a checkout with uncommitted changes (a rehearsal)
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
tool="$root/scripts/release/tool.sh"

allow_dirty=false
if [ "${1:-}" = "--allow-dirty" ]; then allow_dirty=true; shift; fi
[ $# -ge 3 ] || {
    echo "usage: $0 [--allow-dirty] <version> <out-dir> <target>..." >&2
    exit 2
}
version=$1 out=$2
shift 2

workspace_version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' \
    "$root/Cargo.toml")
if [ "$workspace_version" != "$version" ]; then
    echo "the workspace is version $workspace_version, not $version" >&2
    exit 1
fi
if ! $allow_dirty && [ -n "$(git -C "$root" status --porcelain)" ]; then
    echo "the checkout has uncommitted changes; build a release from a clean one" >&2
    exit 1
fi
commit=$(git -C "$root" rev-parse HEAD)
# What `folio --version` names; none for a dirty checkout, which no commit
# describes.
unset FOLIO_COMMIT
if [ -z "$(git -C "$root" status --porcelain)" ]; then export FOLIO_COMMIT="$commit"; fi

for target in "$@"; do
    # Fails here, before any build, for a target that is not released.
    "$tool" asset-name "$target" >/dev/null
    if command -v rustup >/dev/null 2>&1 &&
        ! rustup target list --installed | grep -qx "$target"; then
        echo "the Rust target $target is not installed: rustup target add $target" >&2
        exit 1
    fi
done

mkdir -p "$out"
cargo_home=${CARGO_HOME:-$HOME/.cargo}
sep=$(printf '\037')
# Only for the builds of `folio`: the release tool builds without them.
remap="--remap-path-prefix=$root=/folio$sep--remap-path-prefix=$cargo_home=/cargo"
# The same for the C code that build scripts compile (through the `cc`
# crate, which reads CFLAGS).
# -ffile-prefix-map covers debug information and `__FILE__` alike.
cmap="-ffile-prefix-map=$root=/folio -ffile-prefix-map=$cargo_home=/cargo"

for target in "$@"; do
    name=$("$tool" asset-name "$target")
    if [ -e "$out/$name" ]; then
        echo "$out/$name exists already; build into an empty directory" >&2
        exit 1
    fi
    echo "==> folio $version for $target"
    # `cc` reads only the first of CFLAGS_<target>, CFLAGS_<target_with_
    # underscores>, TARGET_CFLAGS and CFLAGS that is set: the builder's
    # flags from that one, and the mapping, go in the first, through `env`
    # and `printenv` as its name has hyphens.
    target_us=$(printf '%s' "$target" | tr - _)
    if printenv "CFLAGS_$target" >/dev/null; then
        user_cflags=$(printenv "CFLAGS_$target")
    else
        eval "user_cflags=\${CFLAGS_$target_us:-\${TARGET_CFLAGS:-\${CFLAGS:-}}}"
    fi
    env "CFLAGS_$target=$user_cflags $cmap" \
        CARGO_ENCODED_RUSTFLAGS="$remap" cargo build --release --locked --manifest-path "$root/Cargo.toml" \
        --target-dir "$root/target/release-dist/build" \
        --target "$target" -p folio-cli --bin folio
    case "$target" in *windows*) exe=folio.exe ;; *) exe=folio ;; esac
    cp "$root/target/release-dist/build/$target/release/$exe" "$out/$name"
    "$tool" licences --target "$target" --out "$out/THIRD-PARTY-LICENCES-$target.txt"
done
cp "$root/LICENSE" "$root/NOTICE" "$out/"

echo
echo "built folio $version from $commit into $out"
echo "SHA-256:"
for target in "$@"; do
    "$tool" hash "$out/$("$tool" asset-name "$target")"
done
