#!/usr/bin/env bash
# Checks the crates copied into third_party/ against the RustSec advisory
# database, at the releases third_party/crates.txt says they were copied
# from (#1827). cargo-deny matches advisories only against crates of a
# registry, and the copies are path dependencies, so `cargo deny check` on
# the workspaces never reports one. This hands cargo-deny the metadata of a
# package that depends on those releases, written here, so nothing but the
# advisory database is downloaded and no lockfile is needed. The releases'
# own dependencies are in the workspaces' lockfiles, which are checked there.
#
# An advisory that does not apply to the copy, or that its patch fixes, goes
# into deny.toml's `ignore` list with the reason.
#
# Usage: scripts/third-party-advisories.sh
set -euo pipefail
cd "$(dirname "$0")/.."

root=$PWD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Runs cargo-deny's advisory check on the crates a file like
# third_party/crates.txt lists, in the new directory `$2`.
check() {
    local crates=$1 dir=$2
    # A package on disk to stand for the root: cargo-deny runs `cargo fetch`
    # on its manifest, so it names no dependency and nothing is downloaded.
    mkdir -p "$dir/src"
    : >"$dir/src/lib.rs"
    printf '[package]\nname = "folio-third-party"\nversion = "0.0.0"\nedition = "2024"\n' >"$dir/Cargo.toml"
    awk -v dir="$dir" -v root="$root" '
        function join_list(list, item) { return list == "" ? item : list "," item }
        BEGIN {
            registry = "registry+https://github.com/rust-lang/crates.io-index"
            me = "path+file://" dir "#folio-third-party@0.0.0"
            common = "\"features\":{},\"authors\":[],\"categories\":[],\"keywords\":[],\"license\":null,\"license_file\":null,\"description\":null,\"readme\":null,\"repository\":null,\"homepage\":null,\"documentation\":null,\"links\":null,\"publish\":null,\"default_run\":null,\"rust_version\":null,\"metadata\":null,\"edition\":\"2021\""
        }
        /^#/ || NF == 0 { next }
        NF != 3 { print "error: a line of the crates file is not a name, a version and a checksum: " $0 >"/dev/stderr"; failed = 1; exit 1 }
        {
            id = registry "#" $1 "@" $2
            lib = $1; gsub(/-/, "_", lib)
            packages = join_list(packages, "{\"name\":\"" $1 "\",\"version\":\"" $2 "\",\"id\":\"" id "\",\"source\":\"" registry "\",\"dependencies\":[],\"targets\":[],\"manifest_path\":\"" root "/third_party/" $1 "/Cargo.toml\"," common "}")
            dependencies = join_list(dependencies, "{\"name\":\"" $1 "\",\"source\":\"" registry "\",\"req\":\"=" $2 "\",\"kind\":null,\"rename\":null,\"optional\":false,\"uses_default_features\":true,\"features\":[],\"target\":null,\"registry\":null}")
            nodes = join_list(nodes, "{\"id\":\"" id "\",\"dependencies\":[],\"deps\":[],\"features\":[]}")
            deps = join_list(deps, "{\"name\":\"" lib "\",\"pkg\":\"" id "\",\"dep_kinds\":[{\"kind\":null,\"target\":null}]}")
            ids = join_list(ids, "\"" id "\"")
            count++
        }
        END {
            if (failed) exit 1
            if (!count) { print "error: the crates file names no crate" >"/dev/stderr"; exit 1 }
            printf "{\"packages\":[%s,{\"name\":\"folio-third-party\",\"version\":\"0.0.0\",\"id\":\"%s\",\"source\":null,\"dependencies\":[%s],\"targets\":[],\"manifest_path\":\"%s/Cargo.toml\",%s}],", packages, me, dependencies, dir, common >(dir "/metadata.json")
            printf "\"workspace_members\":[\"%s\"],\"workspace_default_members\":[\"%s\"],", me, me >(dir "/metadata.json")
            printf "\"resolve\":{\"nodes\":[%s,{\"id\":\"%s\",\"dependencies\":[%s],\"deps\":[%s],\"features\":[]}],\"root\":\"%s\"},", nodes, me, ids, deps, me >(dir "/metadata.json")
            printf "\"target_directory\":\"%s/target\",\"version\":1,\"workspace_root\":\"%s\",\"metadata\":null}\n", dir, dir >(dir "/metadata.json")
        }
    ' "$crates"

    # Entries of `ignore` that concern the workspaces match nothing here,
    # and whether a release was yanked is not looked up (the registry's index
    # is not fetched). The log would warn that the manifest lacks the crates.
    cargo deny --log-level error --manifest-path "$dir/Cargo.toml" --metadata-path "$dir/metadata.json" \
        --config "$root/deny.toml" check --allow advisory-not-detected --allow index-failure advisories
}

# Every copy is listed, at the version its manifest gives.
for manifest in third_party/*/Cargo.toml; do
    name=$(basename "$(dirname "$manifest")")
    version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$manifest" | head -1)
    if ! grep -qE "^$name ${version//./\\.} " third_party/crates.txt; then
        echo "error: third_party/$name $version is not in third_party/crates.txt" >&2
        exit 1
    fi
done

# A release with a known advisory must be reported, so that a cargo-deny
# that no longer reads this metadata fails here instead of passing.
echo "time 0.1.40 -" >"$tmp/known.txt"
if check "$tmp/known.txt" "$tmp/known" >"$tmp/known.log" 2>&1 ||
    ! grep -q RUSTSEC-2020-0071 "$tmp/known.log"; then
    cat "$tmp/known.log" >&2
    echo "error: cargo-deny did not report the advisory of a release that has one" >&2
    exit 1
fi

check third_party/crates.txt "$tmp/crates"
