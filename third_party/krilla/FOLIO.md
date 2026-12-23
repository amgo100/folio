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
- `src/util.rs`: with the feature `rayon`, deferred values (pages and
  embedded PDF figures) are computed in a thread pool of
  krilla's own, not rayon's global one, so that a thread waiting for one never
  runs other work of Folio's meanwhile, such as another build's queries; at
  once where there is one thread only or none can be started, as in
  WebAssembly; and a panic in one reaches the thread that waits for it,
  where rayon would end the process.
- `src/graphics/image.rs`: images are decoded at once, one after another, with
  that feature too, so that the raw pixels of a document's images are never in
  memory together.

PDF/UA-2, in the order the parts build on each other:

- `src/configure/validate.rs`: the level `Accessibility::UA2`, for PDF 2.0:
  its XMP properties and what it forbids beside what PDF/UA-1 does.
- `src/interchange/tagging/`, `src/serialize.rs`: for PDF 2.0, the document
  and titles in the namespace of PDF 2.0, by its name in ISO 32000-2, notes
  as `FENote` with their type (`Tag::with_note_type`), elements of MathML in
  its namespace (`Tag::MathML`), whose formulas need no alternate description,
  the lists of PDF 2.0
  (`ListNumbering::Unordered`, `Ordered` and `Description`), and elements
  that refer to others (`TagGroup::with_refs`). `generated.rs` comes from
  `generate.toml` through the `codegen` tool of krilla's repository at its
  tag `krilla-v0.8.2`. A PDF of version 1.7 or below is written as before.
- `src/interchange/tagging/mod.rs`, `src/serialize.rs`,
  `src/chunk_container.rs`: files associated with an element
  (`TagGroup::with_files`), such as the MathML of a formula, written once
  each and not listed among the document's embedded files.
- `src/interactive/`, `src/interchange/outline.rs`, `src/serialize.rs`:
  destinations that name the structure element they lead to
  (`XyzDestination::with_element`), by its id or by another
  (`TagTree::with_aliases`), as a link is drawn before the tree is known,
  written beside their page in named
  destinations and in the go-to actions of links and outline items, and the
  error `ValidationError::MissingStructureDestination`.

`crates/folio-pdf/tests/it/ua2.rs` tests these parts.

The whole change is `third_party/patches/krilla.patch` in Folio's
repository; `scripts/patch-third-party.sh` rebuilds this directory from the
release and the patch, and `third_party/README.md` says how to move to a new
release.
