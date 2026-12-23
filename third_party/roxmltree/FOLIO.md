# roxmltree 0.21.3, patched for Folio

This is the crates.io release of `roxmltree` 0.21.3
(https://crates.io/crates/roxmltree/0.21.3), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: MIT OR Apache-2.0 (LICENSE-APACHE, LICENSE-MIT).

Folio's change bounds what parsing an untrusted SVG drawing takes (Folio's
SPEC §14.3, #1851). A document within the limit is parsed as by the release.
Each changed place carries a comment that starts with `Folio:`.

- `src/parse.rs`: the parser counts the names it compares an attribute, a
  namespace, a prefix or an entity with (a long name for more), and the bytes
  that references to entities give. Past four for each byte of the text and
  `MAX_WORK` (2^25) more, the document is `Error::WorkLimitReached`. The
  release compares up to 65,535 attributes of an element with each other,
  which takes six seconds for each such element, and lets references outside
  other entities give any amount of text. A document has at most
  `MAX_ATTRIBUTES` (2^24). `ParsingOptions::work` tells the
  caller how much of `MAX_WORK` a document took, malformed or not, so that
  `usvg` can add up the drawings nested in one.

The whole change is `third_party/patches/roxmltree.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
