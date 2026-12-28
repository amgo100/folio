# resvg 0.47.0, patched for Folio

This is the crates.io release of `resvg` 0.47.0
(https://crates.io/crates/resvg/0.47.0), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE, LICENSE-MIT).

Most of Folio's changes make its floating-point code call the `libm` crate where it
called std's transcendental functions, whose results come from the
platform's maths library, so that SVG figures give the same PDF bytes on
every platform (Folio's SPEC §2.4, decision D-300-1). Each changed place
carries a comment that starts with `Folio:`.

- `src/filter/lighting.rs`: the distant light's direction, the spot
  light's cone and the specular exponents with `libm` (`cosf`, `sinf`,
  `powf`).
- `src/filter/color_matrix.rs`: `hueRotate` with `libm::cosf`/`sinf`.
- `src/filter/component_transfer.rs`: the `gamma` function with
  `libm::powf`.
- `src/filter/iir_blur.rs`: the blur's post-scale with `libm::pow`.
- `src/image.rs`: the decoding of the rasters a drawing embeds (the
  `raster-images` feature, which Folio's page images use since #766)
  follows Folio's own decoders for plain images (`folio-render`): every
  format within the same pixel limit, GIF within the same memory limit
  rather than gif's default of 50 MB, and a GIF's first frame placed at its
  offset on a canvas the size of its screen rather than stretched over it.
- `src/work.rs` (new), `src/lib.rs`: `TreeFilterWork`, the work a drawing's
  filters take, estimated from its tree, and `MAX_FILTER_WORK`, the most
  they may take: Folio refuses or scales down a drawing by it before
  drawing (Folio's SPEC §14.3, D-377-1). It also estimates the passes that
  the layers and pattern tiles outside filters take (`MAX_LAYER_WORK`) and
  the pixels held at once (`MAX_LAYER_PIXELS`), and `tree_scale` gives the
  most pixels a unit that page images may draw the whole drawing with
  (D-1821-1).
- `src/filter/morphology.rs`: `feMorphology` in time that does not depend
  on its radius, with the same result: rows first, then columns, each with
  a sliding window (#377).
- `src/filter/mod.rs`: a filter's region is cut to its layer, which was
  cut to the canvas, so that no primitive makes a larger image, unless it
  repeats a tile; the primitives that need images of one size get them
  (#377).
- `src/geom.rs`, `src/render.rs`, `src/filter/mod.rs`: regions and offsets past the
  range of an integer are cut to it rather than panic (#377).
- `src/filter/turbulence.rs`: `feTurbulence` adds up at most 16 octaves, as
  the rest are too weak to show; its integers wrap at frequencies past
  their range, and any seed is taken (#377).
- `src/filter/convolve_matrix.rs`: a kernel that wraps around the image
  finds its pixel in one step (#377).
- `src/filter/mod.rs`, `src/filter/morphology.rs`,
  `src/filter/box_blur.rs`: values that are no number, and radii past the
  range of an integer, no longer panic in a debug build (#377).
- `Cargo.toml`: depends on `libm`.

The whole change is `third_party/patches/resvg.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
