# Third-party code

This directory holds what Folio takes from other projects.

- `typst/`: the licence and notice of Typst, from which `folio-syntax` and
  `folio-math` derive (see `NOTICE` at the repository root).
- `hayro-interpret/`, `hayro-jpeg2000/`, `hayro-syntax/`, `krilla/`, `krilla-svg/`, `kurbo/`,
  `moxcms/`, `resvg/`, `roxmltree/`, `salsa/`, `simplecss/`, `svgtypes/`,
  `tiny-skia/`, `tiny-skia-path/`, `ttf-parser/`, `usvg/`: patched copies of crates.io
  releases, which the workspace uses in place of the releases through
  `[patch.crates-io]` in the root `Cargo.toml` (and in `fuzz/Cargo.toml`
  and `crates/folio-wasm/Cargo.toml`).

## The patched crates

`salsa` is patched for another reason than the rest (#486, D-486-1). A
query that a cancellation unwinds, `PendingWrite` included, released the
queries waiting for it on other threads as a panicking query does, so a
build that waited saw `Cancelled::PropagatedPanic` for an edit, and Folio
could not tell a panic on another thread from an edit's cancellation. The
copy records, per thread, that the thread is unwinding from a cancellation
it threw itself (`Cancelled::throw`, cleared when the thread next claims a
query), and a claim that unwinds then releases its waiters with
`WaitResult::Cancelled`, as salsa already did for a local cancellation:
they retry and meet the cancellation themselves. `PropagatedPanic` then
always means a panic. The patch can go once salsa releases such claims as
cancelled upstream.

`simplecss`, which reads the style sheets of SVG drawings, is patched for
its limits alone (#1846, SPEC §14.3): it read a style sheet in time that
grew with the square of its length, copied the declarations of a rule for
each of its selectors, and matched a selector of many siblings on the stack.

`roxmltree`, which parses the XML of SVG drawings, is patched for its limits
alone too (#1851, SPEC §14.3): it compared each attribute of an element with
all the others, searched the namespaces and entities one by one, and put no
limit on the text that references to entities give, so that a file of 160 KB
asked for 64 GB. The copy counts that work (`MAX_WORK`).

The crates below are patched for platform-independent output.

SVG figures reach PDF through `usvg` (which parses them with `svgtypes`
and draws arcs with `kurbo`), `tiny-skia-path`, and, for filters, `resvg`
and `tiny-skia` (SPEC §11.1). Their floating-point code called std's
transcendental functions (`sin`, `atan2`, `powf`, …), whose results come
from the platform's maths library: an arrowhead drawn by an SVG marker got
a rotation one unit in the last place apart on aarch64 and x86-64, and so
other PDF bytes (#300). SPEC §2.4 forbids that, and decision D-300-1 chose
to patch the crates: each copy calls the `libm` crate instead, as Folio's
own code does (`clippy.toml`). These patches change nothing for a
document beyond the last bits of these numbers. The copy of `usvg` also
changes what some documents show: besides the COLR limits below, it turns
a JPEG an SVG drawing embeds by its Exif orientation, as browsers show it,
and writes it out with that orientation set to as stored (#708, D-708-1).

`tiny-skia`'s vector types (`src/wide`) pick SSE2 on x86-64, NEON on
aarch64 and, when the compiler is built for WebAssembly with `+simd128`
(`crates/folio-wasm/build.sh`, #1390), WebAssembly's SIMD; otherwise
scalar code. The WebAssembly paths compute as the scalar ones: their
arithmetic, square roots and `nearest` are IEEE-exact; `max` and `min`
are `pmax` and `pmin`, the same comparisons as the scalar
`faster_max` and `faster_min`; `recip_fast` and `recip_sqrt` divide
exactly, as the scalar code does (and `recip_fast` is no longer called,
above); conversions to integers saturate, as Rust's `as` does; and no
relaxed-SIMD or fused multiply-add is enabled. The one difference is
`floor`, which the scalar and SSE2 code take through a conversion to
`i32` and back and WebAssembly computes exactly, as NEON's `vrndmq` does:
they differ only for magnitudes past 2³¹ and in the sign of a zero, as
aarch64 and x86-64 do already. `tests/wasm/browser.mjs` builds the
acceptance lesson and `tests/corpus/figures` in Chromium on the SIMD
build and checks every output against the native digests. The other
crates with WebAssembly SIMD paths (`memchr`, `sha2`, `simd-adler32`,
`zlib-rs`, and `fearless_simd` through `hayro-jbig2`) compute in integers.

The text of SVG figures is set by `usvg` with `ttf-parser`, which also
reads the colour glyphs of fonts that have them. A COLR v1 glyph turns and
skews its layers with `ttf_parser::Transform::new_rotate` and `new_skew`,
which took sines, cosines and tangents from the platform; the copy takes
them from `libm` (#531), and stops a glyph after 10,000 paints, as fonts
are files Folio does not trust (SPEC §14.3); the copy of `usvg` bounds
the SVG a COLR glyph writes and the nodes a drawing's COLR glyphs add, and
what reading a drawing takes whose parts use each other (#1814). The
copy of `usvg` draws no bitmap or SVG glyphs: the bitmaps would escape the
limits figures' rasters are held to, and usvg read SVG glyphs with options
that load the files they name. Such glyphs are drawn with their outlines,
and faces whose colour glyphs are bitmaps or SVG drawings (`CBDT`, `sbix`,
`SVG `), which often have none, stay out of SVG text with a warning
(`folio_pdf::is_bitmap_or_svg_colour`).
`tests/corpus/figures/assets/label.svg` sets text in a COLR v1 font,
`tests/corpus/figures/fonts/FolioColour.ttf`, written by `colour-font.py`
beside the drawing. The copy of `usvg` also sends the two warnings of its
COLR drawing to the `log` crate rather than to standard output.

The PDF writer draws SVG figures through `krilla-svg`, which drew their
text glyph by glyph in krilla's own font code, so colour glyphs in the PDF
were painted by krilla and `skrifa`, with the platform's trigonometry and
none of the limits above. Its copy draws text that is not embedded (Folio
never embeds it) as the paths usvg flattens it to, as `folio-render` does
for the preview (#745). It needs no `libm`.

The copy of `resvg` also estimates, before anything is drawn, how much work
an SVG drawing's filters take (`TreeFilterWork`), with one limit
(`MAX_FILTER_WORK`) that the core, `krilla-svg` and `folio-render` apply:
a small file could ask for hours of filtering (#377, SPEC §14.3).

The PDF writer itself is `krilla`, whose 0.8.2 release cannot write page
transitions, which slides need on the first page of each slide (SPEC
§10.4, §11.1). As SPEC §16.2 provides, its copy adds them
(`PageSettings::with_transition`, written with `pdf-writer`'s transition
writer) until a release has them (#911), and in the same way what PDF/UA-2
needs: the level itself, the namespaces of PDF 2.0 and MathML, files
associated with structure elements and destinations that name elements
(#162; `krilla/FOLIO.md` lists the steps). The copy also takes the angle of
a PostScript shading's axis from `libm::atan2f`, as the other copies do, and
encodes pages and images in a thread pool of its own (#165).
It limits the colour glyphs of a project's own fonts, which it paints
through `skrifa` in ordinary text: a COLR glyph of more than 10,000 paints,
the limit of `ttf-parser`'s copy, or 2²⁰ path segments, every COLR glyph
after a document's have taken 2²² of both together, and a bitmap glyph of
more than 2,048 × 2,048 pixels, or past 2²⁷ in a document, are drawn as
their outlines (SPEC §14.3, #166). A font of no units per em is refused,
and a long PostScript name is cut between characters. krilla draws no SVG
glyphs, as Folio gives it no function that does.

cargo-deny matches RustSec advisories only against registry releases, so
its checks of the workspaces do not see the copies.
`scripts/third-party-advisories.sh`, part of `scripts/check.sh --only
format`, checks the releases `crates.txt` names instead (#1827). When it
reports one, check whether it reaches the copy: fix the copy, move to a
release without it, or list it in `deny.toml` with the reason it does not
apply.

PDF figures that Folio converts to SVG (under PDF/A or PDF/UA, or when
their PDF version is newer than the output's; SPEC §11.1) are read by
`hayro-interpret` and `hayro-syntax`, which `hayro-svg` turns into SVG.
Their calibrated colour (CalGray, CalRGB), shadings and PostScript
calculator functions called the same functions, and are patched the same
way (#304). `tests/corpus/figures/assets/spectrum.pdf`, written by
`spectrum.py` beside it, exercises them.

`hayro-interpret` converts ICC-based and Lab colour, and DeviceCMYK through
its CMYK profile, with `moxcms`, and `hayro-syntax` decodes JPEG 2000
images with `hayro-jpeg2000`. Both fused multiply-adds on some targets only
(aarch64 always, x86-64 when built with FMA) and picked SIMD paths by CPU
at run time, and moxcms took powers and cube roots from `pxfm`, which also
picks a path by CPU: the same figure converted to three different SVGs on
aarch64, on x86-64 with SSE 4.1 or later, and on baseline x86-64 (#312).
Their copies always round a product and a sum apart, as baseline x86-64
did, refuse to build their SIMD features (moxcms's `avx`, `sse`, `avx512`
and `neon`, hayro-jpeg2000's `simd`; the patched `hayro-interpret` and
`hayro-syntax` manifests no longer ask for them), and moxcms computes
pxfm's functions with `libm`. `crates/folio-pdf/tests/data/colour.pdf`,
written by `colour.py` beside it, runs every 8-bit level through these
paths, and `cargo test -p folio-pdf --test it colour::` compares a digest of
its conversion with the one recorded on x86-64. It passes unchanged under
QEMU on aarch64 and on x86-64 CPUs without AVX2 (`Nehalem`) or SSE 4.1
(`qemu64`); before the patch, each of the three gave its own digest.
`pxfm` itself is not patched: moxcms keeps only its `const fn`s, which the
compiler evaluates the same on every host.

PDF figures come from files Folio does not trust (SPEC §14.3), and the two
hayro crates are patched for that too (#333): `hayro-syntax` reads arrays
and dictionaries at most 256 deep and decodes no JPEG 2000, JBIG2 or CCITT image larger than
`hayro_syntax::MAX_IMAGE_BYTES` (256 MiB), and `hayro-interpret` does not
draw a form XObject inside itself, stops a page after a fixed amount of
work, and decodes images only up to `MAX_IMAGE_BYTES` for a page, sending a
warning for each limit reached. Read with `Pdf::new_limited`, a file's
streams take at most `MAX_STREAM_BYTES` (256 MiB) decompressed and its
reading at most `MAX_READ_BYTES` (2 GiB) in all (#376), and functions,
colour spaces and page trees nest only so deep (#382). The rasters and points
that shadings make, the entries of width tables and the search for the end of
an inline image are bounded too (#1809). Folio's image reader
(`folio_core::image::read_image`) converts every PDF figure's page once
and refuses the figure on those warnings and limits, so that `folio check` and
`folio build` give the same error.

Each copy is the release exactly as published on crates.io, with its
licence files, plus Folio's patch. Its `FOLIO.md` says what the patch
changes, and every changed file carries a comment that starts with
`Folio:`.

| Crate | Version | Licence | Patch |
|---|---|---|---|
| hayro-interpret | 0.7.0 | Apache-2.0 OR MIT | `patches/hayro-interpret.patch` |
| hayro-jpeg2000 | 0.3.5 | Apache-2.0 OR MIT | `patches/hayro-jpeg2000.patch` |
| hayro-syntax | 0.7.2 | Apache-2.0 OR MIT | `patches/hayro-syntax.patch` |
| krilla-svg | 0.8.1 | MIT OR Apache-2.0 | `patches/krilla-svg.patch` |
| kurbo | 0.13.1 | Apache-2.0 OR MIT | `patches/kurbo.patch` |
| moxcms | 0.8.1 | BSD-3-Clause OR Apache-2.0 | `patches/moxcms.patch` |
| resvg | 0.47.0 | Apache-2.0 OR MIT | `patches/resvg.patch` |
| roxmltree | 0.21.3 | MIT OR Apache-2.0 | `patches/roxmltree.patch` |
| svgtypes | 0.16.2 | Apache-2.0 OR MIT | `patches/svgtypes.patch` |
| tiny-skia | 0.12.0 | BSD-3-Clause | `patches/tiny-skia.patch` |
| tiny-skia-path | 0.12.0 | BSD-3-Clause | `patches/tiny-skia-path.patch` |
| ttf-parser | 0.25.1 | Apache-2.0 OR MIT | `patches/ttf-parser.patch` |
| usvg | 0.47.0 | Apache-2.0 OR MIT | `patches/usvg.patch` |

`crates.txt` lists them with the SHA-256 of each release's `.crate` file,
the checksum `Cargo.lock` recorded for it before the patch.
`cargo test -p folio-pdf --test it third_party::` fails when a copy calls one of
the float functions `clippy.toml` disallows outside comments and tests,
when either workspace stops using a copy, and when an arrowhead's rotation
or a calculator function's colour in `spectrum.pdf` is not the one `libm`
gives; `cargo test -p folio-pdf --test it colour::` fails when moxcms or
hayro-jpeg2000 converts `colour.pdf` otherwise than recorded.

`polycool`, which kurbo uses to find polynomial roots, is not patched: its
only such calls outside its tests are `2.0f64.powi(-515)`, a power of two,
which every way of computing `powi` gives exactly.

Still unpatched, and outside what the corpus uses: krilla's sweep
gradients (one `atan2`; Folio draws none). `zune-jpeg`, which decodes
JPEG images in PDF figures, plain JPEG figures and, through resvg's
`raster-images`, the JPEGs SVG figures embed for page images (#766), and
`hayro-jbig2` keep their SIMD paths, which compute in integers only.

The copies are not workspace members (`exclude` in the root `Cargo.toml`):
they keep their own lints, and `cargo test --workspace` does not run their
tests.

### Checking and rebuilding the copies

```bash
scripts/patch-third-party.sh --check   # every copy is its release plus its patch
scripts/patch-third-party.sh           # rebuild every copy from crates.io
```

### Moving to a new release

1. Change the crate's version and checksum in `crates.txt`, and its
   version in the root `Cargo.toml` (and in the crates that depend on it).
   The checksum is the one `Cargo.lock` records for the release; take it
   from a lockfile without the patch, or from
   `curl -sL https://static.crates.io/crates/<name>/<name>-<version>.crate | sha256sum`.
2. Run `scripts/patch-third-party.sh`. Where a hunk no longer applies,
   `patch` stops; make the change in `third_party/<crate>/` by hand, and
   look for new calls of the disallowed functions.
3. Run `scripts/patch-third-party.sh --diff <crate>` to write the patch
   again, update the crate's `FOLIO.md` and the table above, and run
   `cargo test -p folio-pdf --test it third_party::` and `scripts/check.sh`.
4. Rebuild the corpus on aarch64 as `tests/README.md` describes, to check
   that the digests still match x86-64, and run
   `cargo test -p folio-pdf --test it colour::` there and on x86-64 without
   AVX2 (below).

### Checking on other CPUs

`cargo test -p folio-pdf --test it colour::` must pass unchanged on aarch64 and
on x86-64 CPUs without AVX2. On x86-64 Linux, QEMU's user-mode emulation
runs it on both (the packages and target of `tests/README.md`'s aarch64
check):

```bash
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
cargo test -p folio-pdf --test it colour:: --no-run --target aarch64-unknown-linux-gnu
QEMU_LD_PREFIX=/usr/aarch64-linux-gnu qemu-aarch64 \
    target/aarch64-unknown-linux-gnu/debug/deps/it-<hash> colour::
cargo test -p folio-pdf --test it colour:: --no-run
for cpu in qemu64 Nehalem Haswell; do
    qemu-x86_64 -cpu $cpu target/debug/deps/it-<hash> colour::
done
```

`cargo test --no-run` prints the path of each test binary.

When upstream gives these crates a way to use `libm` with std, the copies
can go.
