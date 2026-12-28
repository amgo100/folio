# hayro-syntax 0.7.2, patched for Folio

This is the crates.io release of `hayro-syntax` 0.7.2
(https://crates.io/crates/hayro-syntax/0.7.2), unpacked as published, with Folio's
patch applied. Folio uses it through `[patch.crates-io]` in its root
`Cargo.toml`. Its licence is unchanged: Apache-2.0 OR MIT (LICENSE-APACHE,
LICENSE-MIT).

Folio converts a PDF figure to SVG through `hayro-svg`, which reads it with
this crate, where PDF/A or PDF/UA forbids embedding the figure or its PDF
version is newer than the output's (Folio's SPEC §11.1). Folio's changes
make the crate's floating-point code call the `libm` crate where it called
std's transcendental functions, whose results come from the platform's
maths library, so that such figures give the same PDF bytes on every
platform (SPEC §2.4, decisions D-300-1 and #304). Each changed file carries
a comment that starts with `Folio:`.

- `src/math.rs`: `powi_f64` always multiplies by squaring, as it already
  did without the `std` feature, instead of calling `powi`, whose result
  the language leaves unspecified.
- `Cargo.toml`: the `unsafe` feature no longer turns on `hayro-jpeg2000`'s
  `simd` feature, whose paths fearless_simd picks by CPU at run time and
  which fuse multiply-adds on some CPUs only (#312; Folio's own copy of
  hayro-jpeg2000 refuses to build them).

Folio also reads PDF figures from untrusted files (Folio's SPEC §14.3,
#333). These changes bound what reading one may take:

- `src/lib.rs`: `MAX_NESTING` (256), the deepest arrays and dictionaries
  are read, and `MAX_IMAGE_BYTES` (256 MiB, 8,192 × 8,192 pixels at four
  bytes), the most memory the images of one interpretation may take
  decoded, which `hayro-interpret` and Folio's image reader apply.
- `src/byte_reader.rs`: the reader counts how many arrays and dictionaries
  it is inside, and `Reader::nest` refuses one more past `MAX_NESTING`, so
  that 100,000 nested `[` no longer overflow the stack.
- `src/object/array.rs`, `src/object/dict.rs`: skipping an array or a
  dictionary, and reading a dictionary whole, go through `Reader::nest`.
- `src/object/array.rs`: an array item that cannot be read ends the
  iteration instead of panicking (an input found by Folio's `image` fuzz
  target, through `hayro-write`).
- `src/filter/jpx.rs`, `src/filter/jbig2.rs`, `src/filter/ccitt.rs`,
  `src/filter/mod.rs`, `src/object/stream.rs`: an image whose own header
  (JPEG 2000, JBIG2) or decode parameters (CCITT) say it would take more
  than `MAX_IMAGE_BYTES` decoded, at four bytes a pixel or more, is not
  decoded, and fails with a new `DecodeFailure::ImageTooLarge`; its size
  there need not match the image dictionary's, which `hayro-interpret`
  checks.
- `src/object/dict.rs`: `Dict::entries` leaves out an entry that cannot be
  read instead of panicking, as the array iterator does.

What a file may take decompressed is limited where the caller asks for it
(#376), with `Pdf::new_limited`; `Pdf::new` reads as before, for files that
are trusted:

- `src/limits.rs` (new), `src/lib.rs`: `MAX_STREAM_BYTES` (256 MiB), the
  most the streams other than images take decompressed, together and each
  counted once, and the most any filter writes; `MAX_READ_BYTES` (2 GiB),
  the most that reading decompresses and builds, counted every time; and
  `Limits`, the meter that the file's cross-reference table carries. Once
  a limit is reached, nothing more is decompressed. `Room` is what one
  filter may write, and counts what it wrote even where it then failed.
- `src/pdf.rs`: `Pdf::new_limited`, and `Pdf::limit_reached`, which says
  which `Limit` a file reached, so that Folio can refuse the figure;
  `Pdf::lift_limits`, for the embedding, which reads again what Folio has
  read within the limits.
- `src/xref.rs`: the limits passed to the reading and repair of the
  cross-reference table; its entries are charged for, and are at most
  `MAX_OBJECTS`; in a stream, entries of no bytes are refused and a type of
  more than one byte is read whole; the repair checks
  each root once and charges for what it reads again; a file past a limit
  reads no more objects.
- `src/object/stream.rs`, `src/filter/mod.rs`, `src/filter/lzw_flate.rs`,
  `src/filter/run_length.rs`, `src/filter/ascii_85.rs`: Flate, LZW,
  run-length and ASCII85 decoding stop past the limit, with a new
  `DecodeFailure::StreamTooLarge`; a stream's data in the file counts too;
  the arithmetic of the predictors no longer overflows.
- `src/data.rs`: an object stream is kept with its offsets, read once.
- `src/byte_reader.rs`, `src/reader.rs`: `Reader::scanned`, how much a
  reader has read, also where it then failed and was moved back
  (`src/object/mod.rs`); a stream's data that its length passes over is left
  out (`src/object/stream.rs`). Every object looked up (`src/xref.rs`),
  every value of a dictionary (`src/object/dict.rs`) and every item of an
  array (`src/object/array.rs`) is charged for by it each time it is read.
- `src/object/dict.rs`: `Dict::charge` and `Dict::limits`,
  with which `hayro-interpret` counts what it builds, and the steps
  functions take (`Limits::step`).
- `src/page.rs`: page trees nest at most `MAX_NESTING` deep, each node and
  page is charged for, and a page's content streams, joined, are no longer
  than one may be.
- `src/content/mod.rs`, `src/page.rs`, `src/object/array.rs`: the end of an
  inline image is found in time linear in the stream's length (#1809): each
  search goes on from where the last one ended, where the release searched
  the rest of the stream at every `EI`. It gives the same ends. The operators and
  dictionaries it reads to tell whether content follows are charged for
  (`UntypedIter::limited`, `TypedIter::limited`), and the inline images among
  them are read at most 8 deep, which no longer overflows the stack.
  `Array::limits` gives the limits of an array's file.

The whole change is `third_party/patches/hayro-syntax.patch` in Folio's repository;
`scripts/patch-third-party.sh` rebuilds this directory from the release and
the patch, and `third_party/README.md` says how to move to a new release.
