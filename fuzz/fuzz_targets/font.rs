//! The `font` fuzz target: [`folio_testkit::fuzz::font`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::font(data));
