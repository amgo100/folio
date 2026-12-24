#!/bin/sh
# Builds folio-node, the addon that host applications load (SPEC §12.4),
# for some targets into one npm package directory that a host installs and
# bundles without rebuilding (docs/addon.md). The binaries are internal
# build artifacts, not releases (D-75-6): unsigned, kept privately, each
# recorded with the commit it was built from.
#
# Runs on Linux and on macOS; build.ps1 beside it builds the Windows
# binary. Each target is built natively, so a target is one of the host's:
#   Linux:  x86_64-unknown-linux-gnu (the default there)
#   macOS:  aarch64-apple-darwin and x86_64-apple-darwin
#           (rustup target add x86_64-apple-darwin for Intel on Apple silicon)
#
# The build is `cargo build --release --locked -p folio-node` from a clean
# checkout, without debug information, in a target directory of its own,
# with the paths into the checkout and into Cargo's home remapped, as
# scripts/release/build.sh builds `folio`. Where `node` is on the path,
# the binary for the running system is loaded from the package, opens the
# acceptance lesson (crates/folio-node/tests/smoke.mjs) and offers the
# recorded API (tests/compat.mjs --exact) before the script ends.
#
# Usage: scripts/addon/build.sh [--allow-dirty] [--into <package-dir>] [--pack] [<target>...]
#   --allow-dirty  build from a checkout with uncommitted changes (a rehearsal;
#                  the record says so)
#   --into         add the binaries to a package another system built from the
#                  same commit (by default target/addon-dist/folio-node-<api>-<commit>)
#   --pack         also write the package as an npm tarball beside its directory,
#                  folio-node-<api>-<commit>.tgz
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
tool="$root/scripts/release/tool.sh"

allow_dirty=false into="" pack=false
while [ $# -gt 0 ]; do
    case "$1" in
        --allow-dirty) allow_dirty=true; shift ;;
        --into) [ $# -ge 2 ] || { echo "--into needs a directory" >&2; exit 2; }
            into=$2; shift 2 ;;
        --pack) pack=true; shift ;;
        -*) echo "usage: $0 [--allow-dirty] [--into <package-dir>] [--pack] [<target>...]" >&2
            exit 2 ;;
        *) break ;;
    esac
done

host=$(rustc -vV | sed -n 's/^host: //p')
[ $# -ge 1 ] || set -- "$host"

# The napi-rs name of each target's system, which index.js looks for.
platform_of() {
    case "$1" in
        x86_64-unknown-linux-gnu) echo linux-x64-gnu ;;
        aarch64-unknown-linux-gnu) echo linux-arm64-gnu ;;
        aarch64-apple-darwin) echo darwin-arm64 ;;
        x86_64-apple-darwin) echo darwin-x64 ;;
        *) return 1 ;;
    esac
}
library_of() {
    case "$1" in
        *-apple-darwin) echo libfolio_node.dylib ;;
        *) echo libfolio_node.so ;;
    esac
}

for target in "$@"; do
    if ! platform_of "$target" >/dev/null; then
        echo "folio-node is not built here for $target; this script builds" >&2
        echo "x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu, aarch64-apple-darwin and" >&2
        echo "x86_64-apple-darwin, and scripts/addon/build.ps1 builds Windows" >&2
        exit 1
    fi
    case "$(uname -s):$target" in
        Linux:*-linux-gnu | Darwin:*-apple-darwin) ;;
        *) echo "build $target on its own system, not on $(uname -s)" >&2; exit 1 ;;
    esac
    if command -v rustup >/dev/null 2>&1 &&
        ! rustup target list --installed | grep -qx "$target"; then
        echo "the Rust target $target is not installed: rustup target add $target" >&2
        exit 1
    fi
done

dirty=false
if [ -n "$(git -C "$root" status --porcelain)" ]; then
    if ! $allow_dirty; then
        echo "the checkout has uncommitted changes; build from a clean one" >&2
        echo "(or rehearse with --allow-dirty)" >&2
        exit 1
    fi
    dirty=true
fi
commit=$(git -C "$root" rev-parse HEAD)
short=$(git -C "$root" rev-parse --short=12 HEAD)
compiler=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$root/Cargo.toml")
api=$(sed -n 's/^pub const API_VERSION: &str = "\(.*\)";/\1/p' \
    "$root/crates/folio-node/src/version.rs")
[ -n "$compiler" ] && [ -n "$api" ] || {
    echo "cannot read the compiler or API version from the checkout" >&2
    exit 1
}

pkg=${into:-$root/target/addon-dist/folio-node-$api-$short}
# Absolute, as npm and Node's require read the path from other directories.
mkdir -p "$pkg"
pkg=$(cd "$pkg" && pwd)
if [ -f "$pkg/package.json" ]; then
    # One package holds the binaries of one commit, so that a host loads
    # the same compiler and API on every system.
    theirs=$(sed -n 's/^ *"commit": *"\([^"]*\)".*/\1/p' "$pkg/package.json")
    if [ "$theirs" != "$commit" ]; then
        echo "$pkg was built from ${theirs:-another commit}, not $commit" >&2
        exit 1
    fi
else
    mkdir -p "$pkg/build"
    cat >"$pkg/package.json" <<EOF
{
  "name": "@folio/node",
  "version": "$api",
  "private": true,
  "description": "Folio as a Node.js native addon for host applications (prebuilt; docs/addon.md).",
  "license": "Apache-2.0",
  "main": "index.js",
  "files": ["index.js", "*.node", "build/", "dictionaries/", "LICENSE", "NOTICE", "THIRD-PARTY-LICENCES-*.txt"],
  "folio": {
    "commit": "$commit",
    "compiler": "$compiler",
    "api": "$api"
  }
}
EOF
    cp "$root/scripts/addon/index.js" "$root/LICENSE" "$root/NOTICE" "$pkg/"
    # Spell checking's dictionaries, which the host loads (D-1587-1).
    cp -R "$root/dictionaries" "$pkg/"
fi

cargo_home=${CARGO_HOME:-$HOME/.cargo}
sep=$(printf '\037')
remap="--remap-path-prefix=$root=/folio$sep--remap-path-prefix=$cargo_home=/cargo"
cmap="-ffile-prefix-map=$root=/folio -ffile-prefix-map=$cargo_home=/cargo"
build_dir="$root/target/addon-dist/build"
rustc_version=$(rustc -V)
# The commit that `version()` and Studio name; none for a dirty checkout,
# which no commit describes.
unset FOLIO_COMMIT
if ! $dirty; then export FOLIO_COMMIT="$commit"; fi

for target in "$@"; do
    platform=$(platform_of "$target")
    node_file="folio-node.$platform.node"
    echo "==> folio-node (API $api, compiler $compiler) for $target"
    target_us=$(printf '%s' "$target" | tr - _)
    if printenv "CFLAGS_$target" >/dev/null; then
        user_cflags=$(printenv "CFLAGS_$target")
    else
        eval "user_cflags=\${CFLAGS_$target_us:-\${TARGET_CFLAGS:-\${CFLAGS:-}}}"
    fi
    # Without the release profile's line tables, which would make the
    # addon five times its size in every host's installer; symbols stay,
    # so a backtrace still names its functions.
    env "CFLAGS_$target=$user_cflags $cmap" \
        CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_STRIP=debuginfo \
        CARGO_ENCODED_RUSTFLAGS="$remap" cargo build --release --locked \
        --manifest-path "$root/Cargo.toml" --target-dir "$build_dir" \
        --target "$target" -p folio-node --lib
    cp "$build_dir/$target/release/$(library_of "$target")" "$pkg/$node_file"
    "$tool" licences --package folio-node --target "$target" \
        --out "$pkg/THIRD-PARTY-LICENCES-$target.txt"

    sha=$("$tool" hash "$pkg/$node_file" | cut -d' ' -f1)
    glibc=null
    case "$target" in
        *-linux-gnu)
            if command -v objdump >/dev/null 2>&1; then
                floor=$(objdump -T "$pkg/$node_file" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)
                glibc="\"${floor#GLIBC_}\""
            fi ;;
    esac
    cat >"$pkg/build/$platform.json" <<EOF
{
  "target": "$target",
  "file": "$node_file",
  "sha256": "$sha",
  "commit": "$commit",
  "dirty": $dirty,
  "compiler": "$compiler",
  "api": "$api",
  "rustc": "$rustc_version",
  "glibc": $glibc,
  "system": "$(uname -sm)"
}
EOF
done

# The binary for the running system, loaded the way a host loads it.
if command -v node >/dev/null 2>&1; then
    for target in "$@"; do
        [ "$target" = "$host" ] || continue
        echo "==> loading the package in node $(node --version)"
        node "$root/crates/folio-node/tests/smoke.mjs" "$pkg" "$root/tests/corpus/lesson"
        node "$root/crates/folio-node/tests/compat.mjs" "$pkg" \
            "$root/crates/folio-node/tests/api-surface.json" --exact
    done
else
    echo "node is not on the path: the package was not loaded" >&2
fi

if $pack; then
    # npm names the tarball by package and version alone; the commit keeps
    # the tarballs of two builds apart.
    tarball=$(cd "$pkg" && npm pack --silent --pack-destination "$pkg/..")
    mv "$pkg/../$tarball" "$pkg/../folio-node-$api-$short.tgz"
    echo "packed $(dirname "$pkg")/folio-node-$api-$short.tgz"
fi

echo
echo "built folio-node $api (compiler $compiler) from $commit$($dirty && echo ' with uncommitted changes') into $pkg"
for target in "$@"; do
    platform=$(platform_of "$target")
    echo "  folio-node.$platform.node  $(sed -n 's/^ *"sha256": "\(.*\)",$/\1/p' "$pkg/build/$platform.json")"
done
