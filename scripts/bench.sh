#!/usr/bin/env bash
# Benchmarks (SPEC §14.1). Usage:
#   scripts/bench.sh [--base <rev>]  the regression gate: instruction counts
#                                    of this checkout against <rev>
#   scripts/bench.sh --reference [--base <rev>]
#                                    the same for the full compiles of the
#                                    reference document (the benchmark group
#                                    `reference`), which the gate leaves out:
#                                    they take long under Callgrind
#   scripts/bench.sh --live [--base <rev>]
#                                    the same for one frame of the live
#                                    target (the benchmark group `live`):
#                                    the acceptance lesson's animation and
#                                    live region (SPEC §10.3, §10.6, #1307)
#   scripts/bench.sh --wall          wall-clock times against the limits
#
# The gate builds the benchmarks of crates/folio-testkit/benches at <rev>
# (by default where this branch left main: the merge base with origin/main,
# or the commit before HEAD when HEAD is on main), records their counts as
# a baseline, then runs them here and fails when one executes more than 3%
# more instructions, or when a benchmark on either side records none (when
# Callgrind counted nothing). Run it on a branch that is performance work or
# changes the incremental machinery (query boundaries, cache keys, what is
# memoised), and on main at the end of each epic with --base <main at the
# epic's start> (CLAUDE.md). Run --reference on a branch that runs the gate
# and changes what every compile does past Style, in each epic's pass with
# the same --base, and at each milestone's close. It needs Valgrind and
# gungraun-runner of the version in Cargo.lock:
#   cargo install gungraun-runner --version <version> --locked
#
# --wall times the M0 exit check, the M1 exit check and the reference
# document with an optimised build: full compile, edits, the preview path
# (edit to pages), a stylesheet edit, three variants against the same builds in processes of their
# own (target 1.2×, D-859-2), the live targets in process (a frame of the
# acceptance lesson's animation and a second of it, its region at a new
# value, its next step and its slider dragged; #1307, #1310), times per
# stage and a typing session. The M1 exit check is an edit written to the acceptance
# exam (tests/corpus/acceptance) while `folio watch`'s preview serves it, timed until a websocket client
# has the changed pages' display lists. It fails only when the M0 exit
# check exceeds 200 ms or the M1 exit check 80 ms (p95).
# Its numbers mean something on the reference machine of SPEC §14.1; run it
# there nightly.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(pwd)

step() { printf '\n==> %s\n' "$*"; }

if [[ "${1:-}" == "--wall" ]]; then
    shift
    exec cargo run --locked --release -p folio-testkit --bin folio-wall -- --check "$@"
fi

base=""
# The benchmark group to run: `compile` by default, `reference` with
# --reference. Gungraun filters benchmarks by FILE::GROUP::FUNCTION::ID.
group=compile
while (( $# > 0 )); do
    case "$1" in
        --base)
            base=${2:?"--base needs a revision"}
            shift 2
            ;;
        --reference)
            group=reference
            shift
            ;;
        --live)
            group=live
            shift
            ;;
        *)
            echo "usage: scripts/bench.sh [--reference | --live] [--base <rev>] | --wall" >&2
            exit 2
            ;;
    esac
done
filter="compile::$group::*"

if ! command -v valgrind >/dev/null; then
    echo "Valgrind is not installed" >&2
    exit 1
fi
version=$(sed -n '/^name = "gungraun"$/{n;s/^version = "\(.*\)"/\1/p;}' Cargo.lock)
if ! gungraun-runner --version 2>/dev/null | grep -qF "$version"; then
    echo "gungraun-runner $version is not installed: cargo install gungraun-runner --version $version --locked" >&2
    exit 1
fi

if [[ -z "$base" ]]; then
    main=origin/main
    git rev-parse --verify -q "$main" >/dev/null || main=main
    base=$(git merge-base HEAD "$main")
    if [[ "$base" == "$(git rev-parse HEAD)" ]]; then
        base=$(git rev-parse HEAD^)
    fi
fi
base=$(git rev-parse --verify "$base^{commit}")

# The baseline and the comparison share Gungraun's output directory. The
# baseline builds in a target directory of its own, kept between runs:
# sharing one would let cargo take the baseline's build of a workspace
# crate for this checkout's.
home="$root/target/gungraun-gate"
worktree="$root/target/bench-base"
base_target="$root/target/bench-base-target"
rm -rf "$home"
# A worktree that a `cargo clean` deleted is still registered until pruned.
cleanup() {
    git worktree remove --force "$worktree" >/dev/null 2>&1 || true
    git worktree prune
}
trap cleanup EXIT
cleanup

# Rust links with LLD on x86_64 Linux, and Valgrind 3.22 cannot always read
# the symbols of a binary LLD lays out without separate code segments:
# Callgrind then counts nothing, and every benchmark looks infinitely slower
# (#662). Both builds get the same flag (on every Linux host: it is GNU ld's
# default), so the comparison stays like for like. It is appended to the
# rustflags the environment sets, which replace those of Cargo's config
# files for both builds alike.
if [[ "$(uname -s)" == Linux ]]; then
    link_arg="-C link-arg=-Wl,-z,separate-code"
    if [[ -n "${CARGO_ENCODED_RUSTFLAGS+set}" ]]; then
        # Cargo reads this one first and ignores RUSTFLAGS.
        export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+$CARGO_ENCODED_RUSTFLAGS$'\x1f'}${link_arg// /$'\x1f'}"
    else
        export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$link_arg"
    fi
fi

# Fails unless every benchmark whose Callgrind files under $home end in
# `.$1` (`out` for this checkout's run, `out.base@base` for the baseline)
# counted instructions: the sum of the `summary:` lines' first event (Ir)
# over the benchmark's Callgrind files, one per thread, must not be zero.
check_counts() {
    local suffix=$1 dir file total empty=() found=0
    while IFS= read -r -d '' dir; do
        local files=()
        for file in "$dir"/callgrind.*."$suffix"; do
            [[ -f "$file" ]] && files+=("$file")
        done
        (( ${#files[@]} > 0 )) || continue
        found=1
        total=$(awk '/^events:/ && $2 != "Ir" { bad = 1 }
                     /^summary:/ { n += $2 }
                     END { if (bad) print -1; else printf "%.0f\n", n }' "${files[@]}")
        if [[ "$total" == -1 ]]; then
            echo "error: ${dir#"$home"/}: Callgrind's first event is not Ir" >&2
            exit 1
        fi
        (( total > 0 )) || empty+=("${dir#"$home"/}")
    done < <(find "$home" -mindepth 1 -type d -print0)
    if (( ! found )); then
        echo "error: no Callgrind output with the suffix .$suffix under $home" >&2
        exit 1
    fi
    if (( ${#empty[@]} > 0 )); then
        echo "error: these benchmarks recorded 0 instructions, so Callgrind counted nothing:" >&2
        printf '  %s\n' "${empty[@]}" >&2
        echo "Valgrind could probably not read the benchmark binary's symbols (#662)." >&2
        exit 1
    fi
}

bench=(cargo bench --locked -p folio-testkit --bench compile --)
step "baseline: $(git log -1 --format='%h %s' "$base") (group $group)"
git worktree add --detach "$worktree" "$base" >/dev/null
base_benches="$worktree/crates/folio-testkit/benches/compile.rs"
# A baseline from before the group `reference` existed (#85) has every
# benchmark in `compile`, and none of the reference group's: the gate's
# baseline then also runs that commit's full compiles of the reference
# document, which this checkout no longer compares, until the branch's
# merge base has the group.
if [[ -f "$base_benches" ]] \
    && { [[ "$group" == compile ]] || grep -q "name = $group," "$base_benches"; }; then
    (cd "$worktree" && CARGO_TARGET_DIR="$base_target" "${bench[@]}" --save-baseline=base --home="$home" "$filter")
    check_counts 'out.base@base'
    compare=(--baseline=base)
else
    echo "the baseline has no benchmarks of the group $group; recording this checkout only"
    compare=()
fi

step "this checkout: $(git log -1 --format='%h %s' HEAD)$(git diff --quiet HEAD || echo ' (with changes)') (group $group)"
# Gungraun exits with code 3 when a benchmark exceeds its regression limit
# of 3% more instructions, which the benchmarks set.
"${bench[@]}" ${compare[@]+"${compare[@]}"} --home="$home" "$filter"
check_counts out
if (( ${#compare[@]} > 0 )); then
    step "no regressions"
else
    step "recorded this checkout; nothing was compared"
fi
