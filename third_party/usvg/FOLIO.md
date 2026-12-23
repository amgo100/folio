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
- `src/parser/folio_work.rs` (new), `src/parser/mod.rs`,
  `src/parser/converter.rs`, `src/parser/mask.rs`, `src/parser/clippath.rs`,
  `src/parser/paint_server.rs`, `src/parser/filter.rs`,
  `src/parser/marker.rs`, `src/parser/style.rs`, `src/parser/switch.rs`,
  `src/parser/text.rs`, `src/parser/units.rs`, `src/parser/svgtree/mod.rs`,
  `src/parser/svgtree/parse.rs`, `src/parser/svgtree/text.rs`,
  `src/text/flatten.rs`: limits on what
  reading a drawing takes, as its masks, patterns, clip paths, filters and
  markers can use each other (Folio's SPEC §14.3, D-1814-1). A meter of the
  thread, shared with the drawings nested in the one read, counts the
  elements converted again for each shape that uses them, the paint servers
  copied for each, the steps of the searches for circles and along `href`
  chains, the children left out, the style rules tried for each element and
  the elements a selector is tried from (#1846), the lists that shapes and
  texts inherit, and how deep the parts and nested drawings are inside each
  other: a circle of three or more overflowed the stack. Past a limit
  nothing more is converted, and the drawing is `Error::TooMuchWork`. A COLR
  glyph's drawing has limits of its
  own and a meter of its own. A compressed drawing decompresses to at most
  256 MiB. The work of parsing a nested drawing's XML, the
  attributes that style declarations set, the size of what each `use` shows, as it is read again, the elements that `tref`
  searches, the text that `use` and `tref` copy, the ancestors searched for a value to
  inherit and how deep texts are nested, a level as 8, count too; a drawing has at most
  4,000,000 XML nodes and, with the copies of `use`, 2^24 attributes; and one
  nested in another is refused with it for its XML (#1851).
- `src/text/layout.rs`, `src/parser/text.rs`, `src/parser/mod.rs`: a text is laid out in time that grows
  with its length and not with its square (#1865). The place of each
  character, the clusters of each span and the bounds of the text are found
  once; the text is shaped once for all the spans that shape it alike, where
  usvg shaped all of it for each `tspan`; and a segment of a path is compared
  only with the clusters that may be on it. Shaping a text again, reading a
  path again for each text along it, and what can still take the square of a
  text (the segments of a path each chunk looks for its place on, `dx` that goes back along a path, spans shifted each otherwise in a
  vertical text) count with the meter above. Lengths along a
  path are measured no finer than numbers can be, where the search had no end.
  Glyphs of a span in
  another font take the place of whole clusters: where one font joins
  letters that another does not, usvg lost or repeated letters, or panicked.
- `src/tree/mod.rs`: the walks over a tree (`has_text_nodes` and those that
  collect its paint servers, clip paths, masks and filters) visit what
  several nodes share once, and look up what they found by address, with the
  same result (#1814).
- `Cargo.toml`: depends on `libm`.

The whole change is `third_party/patches/usvg.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
