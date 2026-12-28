//! The `data` fuzz target: [`folio_testkit::fuzz::data`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::data(data));
