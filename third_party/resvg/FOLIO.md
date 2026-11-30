# resvg 0.47.0, patched for Folio

This is the crates.io release of `resvg` 0.47.0
(https://crates.io/crates/resvg/0.47.0), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE, LICENSE-MIT).

Folio's changes make its floating-point code call the `libm` crate where it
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
- `Cargo.toml`: depends on `libm`.

The whole change is `third_party/patches/resvg.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
