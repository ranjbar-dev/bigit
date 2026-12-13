//! Parses arbitrary bytes as a `.bigit-ci.yml` through the full lint path.
#![no_main]

use bigit_ci::{NoIncludes, ParseOptions, lint};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(src) = std::str::from_utf8(data) {
        let r = lint(src, &NoIncludes, &ParseOptions::default());
        assert_eq!(r.valid, r.errors.is_empty());
    }
});
