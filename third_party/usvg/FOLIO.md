# usvg 0.47.0, patched for Folio

This is the crates.io release of `usvg` 0.47.0
(https://crates.io/crates/usvg/0.47.0), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE, LICENSE-MIT).

Folio's changes make its floating-point code call the `libm` crate where it
called std's transcendental functions, whose results come from the
platform's maths library, so that SVG figures give the same PDF bytes on
every platform (Folio's SPEC §2.4, decision D-300-1). Each changed place
carries a comment that starts with `Folio:`.

- `src/parser/marker.rs`: the angle of markers with `orient="auto"` (and
  `auto-start-reverse`) with `libm::atan2f`. This is the call that gave
  arrowheads other rotations on aarch64 than on x86-64 (#300).
- `src/parser/units.rs`: the diagonal for percentages and the named font
  sizes multiply out instead of calling `powi`.
- `src/text/colr.rs`: the two warnings of COLR glyph drawing (sweep
  gradients and blend modes it does not draw) go to the `log` crate, as
  usvg's other warnings do, instead of standard output, where Folio's
  command line writes its JSON diagnostics (#531).
- `src/text/colr.rs`, `src/text/flatten.rs`, `src/parser/converter.rs`:
  limits on COLR glyphs, as fonts are files Folio does not trust (Folio's
  SPEC §14.3, #531). A glyph may spend 1 MiB (`GLYPH_BUDGET`: the bytes
  of the outlines it builds and of the path data it writes, and 64 for each
  element and, since #730, each transform), and the COLR glyphs of one drawing may add 200,000 nodes
  (`MAX_COLR_NODES`), after which no more are painted; a glyph past either
  is drawn with its plain outline. An SVG image nested in a drawing
  draws its COLR glyphs with their outlines (`Options::folio_no_colr`), so
  that it cannot add nodes past the limit of the drawing that holds it.
- `src/text/flatten.rs`: no bitmap glyphs (`CBDT`, `sbix`, `EBDT`,
  `bdat`) and no SVG glyphs: the bitmaps would escape the limits on
  figures' rasters, and SVG glyphs were parsed with options that load the
  files they name. Such glyphs are drawn with their outlines.
- `src/text/flatten.rs`, `src/text/colr.rs`, `src/text/mod.rs`,
  `src/parser/converter.rs`: COLR glyphs are
  painted with the colour of their text's fill as the foreground colour
  (black for a gradient or pattern fill, or none), not always black, and
  painted again for another colour only when they use the foreground: a
  glyph is first painted with a sentinel foreground (`colr::SENTINEL`), and
  that drawing serves every colour unless a paint or stop came back in the
  sentinel's colour (#730). The painting of one drawing's COLR glyphs may
  spend 16 MiB (`MAX_COLR_PAINTED`), so that neither many colours nor many
  glyphs past their budget can paint without end; past it, glyphs are
  drawn with their outlines.
- `src/parser/folio_exif.rs`, `src/parser/image.rs`,
  `src/parser/filter.rs`, `src/parser/mod.rs`, `src/writer.rs`: a JPEG
  image the drawing embeds (`<image>`, `feImage`) is turned or mirrored as its Exif
  `Orientation` says, as browsers show it: it is fitted to its box at the
  size turned, and drawn at its stored size inside a group whose transform
  turns it (#708, D-708-1). `src/writer.rs` writes such a JPEG with its
  orientation set to 1, as the group that holds it already turns it, so
  that a reader that honours Exif data (a browser) does not turn it again.
- `Cargo.toml`: depends on `libm`.

The whole change is `third_party/patches/usvg.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
