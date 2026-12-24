#!/bin/sh
# Gives the workspace another version, such as the next pre-release: in the
# root Cargo.toml, the exam package that the compiler carries, the lockfiles
# that name the workspace's crates, and the projects of the corpus and the
# guide and the tests that pin the running compiler. Changes files only;
# review and commit them as any other change (docs/release.md).
#
# Usage: scripts/release/set-version.sh <version>
set -eu
cd "$(dirname "$0")/../.."
[ $# -eq 1 ] || { echo "usage: $0 <version>" >&2; exit 2; }
new=$1
printf '%s\n' "$new" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?' || {
    echo "$new is not a version such as 0.1.0 or 0.1.0-alpha.2" >&2
    exit 2
}
old=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[ -n "$old" ] || { echo "cannot read the version from Cargo.toml" >&2; exit 1; }
[ "$old" != "$new" ] || { echo "the workspace is version $new already" >&2; exit 1; }
was=$(printf '%s' "$old" | sed 's/\./\\./g')

# GNU and BSD sed take -i differently, so through a temporary file.
edit() {
    sed "$1" "$2" >"$2.set-version" && cat "$2.set-version" >"$2"
    rm -f "$2.set-version"
}
edit "/^\[workspace\.package\]/,/^\[/s/^version = \"$was\"/version = \"$new\"/" Cargo.toml
edit "/^\[package\]/,/^\[/s/^version = \"$was\"/version = \"$new\"/" \
    crates/folio/packages/exam/folio-package.toml

# A pin in a manifest, or in a string of a test.
git grep -lE "compiler = \\\\?\"$was" -- tests docs/guide docs/notes crates/folio/tests \
    crates/folio-cli crates/folio-node crates/folio-preview packages |
    while IFS= read -r file; do
        edit "s/compiler = \\(\\\\*\\)\"$was/compiler = \\1\"$new/" "$file"
    done
edit "s/such as \`\"$was\"\`/such as \`\"$new\"\`/; s/^exam $was:/exam $new:/" docs/guide/cli.md

for manifest in Cargo.toml fuzz/Cargo.toml crates/folio-wasm/Cargo.toml tests/wasm/Cargo.toml; do
    cargo metadata --format-version 1 --manifest-path "$manifest" >/dev/null
done
echo "the workspace is version $new, was $old; build and test before committing"
