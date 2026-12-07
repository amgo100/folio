//! The `omml` fuzz target: [`folio_testkit::fuzz::omml`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::omml(data));
