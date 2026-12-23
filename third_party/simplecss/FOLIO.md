# simplecss 0.2.2, patched for Folio

This is the crates.io release of `simplecss` 0.2.2
(https://crates.io/crates/simplecss/0.2.2), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE, LICENSE-MIT).

Folio's changes bound what reading an untrusted SVG drawing's style sheets
takes (Folio's SPEC §14.3, #1846). They change no rule that is read and no
element that a rule matches. Each changed place carries a comment that starts
with `Folio:`.

- `src/stream.rs`: an error's position is its offset in bytes on one line. The
  release counted rows and columns from the start of the text at every plain
  number, for an error that it dropped, so that a style sheet took time that
  grew with the square of its length.
- `src/lib.rs`: the rules of a list of selectors share their declarations,
  where the release copied them for each.
- `src/selector.rs`: matching along siblings and parents is a loop, where the
  release went deeper on the stack for each, and so are comments in a
  selector.

The whole change is `third_party/patches/simplecss.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
