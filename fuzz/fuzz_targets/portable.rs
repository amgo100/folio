//! The `portable` fuzz target: [`folio_testkit::fuzz::portable`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::portable(data));
