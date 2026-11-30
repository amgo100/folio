# ttf-parser 0.25.1, patched for Folio

This is the crates.io release of `ttf-parser` 0.25.1
(https://crates.io/crates/ttf-parser/0.25.1), unpacked as published, with
Folio's patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE, LICENSE-MIT).

`usvg` sets the text of SVG figures with it, and draws colour glyphs
through it. Folio's changes make its floating-point code call the `libm`
crate where it called std's transcendental functions, whose results come
from the platform's maths library, so that SVG text set in colour fonts
gives the same PDF bytes on every platform (Folio's SPEC §2.4, decision
D-300-1, #531). Each changed place carries a comment that starts with
`Folio:`.

- `src/lib.rs`: `Transform::new_rotate` and `Transform::new_skew`, which
  turn and skew the layers of COLR v1 glyphs, with `libm::cosf`,
  `libm::sinf` and `libm::tanf`.
- `src/tables/colr.rs`: a COLR glyph stops painting after 10,000 paints
  (`MAX_PAINTS`), the layers of COLR v0 glyphs it names counted with its
  paints, and `Table::paint` then answers `None`, as it does for a glyph
  deeper than its 64 levels, so that the caller draws the glyph's outline
  instead of part of it. Upstream bounds only the depth of its paint graph, so
  nested lists of 255 layers each painted 255 to the power of their depth
  times, and a bad font could hang a build (Folio's SPEC §14.3).
- `Cargo.toml`: depends on `libm`.

The whole change is `third_party/patches/ttf-parser.patch` in Folio's
repository; `scripts/patch-third-party.sh` rebuilds this directory from the
release and the patch, and `third_party/README.md` says how to move to a new
release.
