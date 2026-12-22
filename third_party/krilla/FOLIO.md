# krilla 0.8.2, patched for Folio

This is the crates.io release of `krilla` 0.8.2
(https://crates.io/crates/krilla/0.8.2), unpacked as published, with
Folio's patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: MIT OR Apache-2.0 (as its
`Cargo.toml` states; the release carries no licence files).

krilla writes Folio's PDFs. Its release has no page transitions, which
Folio's slides need on the first page of each slide (Folio's SPEC §10.4,
§11.1), and no PDF/UA-2, which Folio writes where a project asks for it
(SPEC §8.3, §11.1); Folio's SPEC §16.2 has Folio patch a vendored copy until
a krilla release has them. Each changed place carries a comment that starts with
`Folio:`.

- `src/page.rs`: `PageSettings::with_transition` and `PageTransition`, with
  its `TransitionStyle` and `TransitionDirection`: the page's `/Trans`
  dictionary, written with `pdf-writer`'s transition writer (its style,
  duration, direction and motion).
- `src/graphics/shading_function.rs`, `Cargo.toml`: the angle of a
  PostScript shading's axis with `libm::atan2f`, where it called std's
  `atan2`, whose result comes from the platform's maths library, so that
  gradients give the same PDF bytes on every platform (Folio's SPEC §2.4,
  decision D-300-1).

PDF/UA-2, in the order the parts build on each other:

- `src/configure/validate.rs`: the level `Accessibility::UA2`, for PDF 2.0:
  its XMP properties and what it forbids beside what PDF/UA-1 does.

The whole change is `third_party/patches/krilla.patch` in Folio's
repository; `scripts/patch-third-party.sh` rebuilds this directory from the
release and the patch, and `third_party/README.md` says how to move to a new
release.
