//! The `package` fuzz target: [`folio_testkit::fuzz::package`].

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| folio_testkit::fuzz::package(data));
