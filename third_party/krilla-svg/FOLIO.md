# krilla-svg 0.8.1, patched for Folio

This is the crates.io release of `krilla-svg` 0.8.1
(https://crates.io/crates/krilla-svg/0.8.1), unpacked as published, with
Folio's patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: MIT OR Apache-2.0 (as its
`Cargo.toml` states; the release carries no licence files).

krilla-svg draws SVG figures in Folio's PDFs. It drew the text of a drawing
glyph by glyph through krilla's own font code, also when the text is not
embedded, so colour glyphs were painted by krilla and `skrifa`: with the
platform's trigonometry, without the limits Folio's copy of `usvg` sets on
COLR glyphs, and with another foreground colour than Folio's preview,
which draws the paths `usvg` flattens the text to (#745). Each changed place
carries a comment that starts with `Folio:`.

- `src/group.rs`: text that is not embedded (`SvgSettings::embed_text` is
  false, as Folio always sets it) is drawn as `usvg::Text::flattened`,
  through the same code as the drawing's other paths.

`render_svg_glyph` (for SVG glyphs of OpenType fonts in krilla's own text)
still sets text through krilla's fonts; Folio does not register it with
krilla, and must not without routing its text through `flattened` too.

- `src/image.rs`, `Cargo.toml`: a GIF the drawing embeds is drawn as its
  first frame placed at its offset on a transparent canvas the size of the
  GIF's screen, as Folio's page images and plain GIF figures show it,
  rather than the frame alone stretched over the screen (#775); this needs
  `gif`.

- `src/filter.rs`, `src/lib.rs`: filters are rasterised with fewer pixels
  where the filters of the drawing together would take more work than
  `resvg::MAX_FILTER_WORK`, each in proportion to its share, and never with
  less than a pixel on a side (Folio's SPEC §14.3, D-377-1).

The whole change is `third_party/patches/krilla-svg.patch` in Folio's
repository; `scripts/patch-third-party.sh` rebuilds this directory from the
release and the patch, and `third_party/README.md` says how to move to a new
release.
