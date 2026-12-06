//! The `template` fuzz target: [`folio_testkit::fuzz::template`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::template(data));
