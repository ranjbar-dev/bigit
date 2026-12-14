//! Arbitrary HTML through the sanitiser: the output must satisfy the allowlist invariant
//! (`bigit_markdown_fuzz::assert_safe`), not merely not panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let html = String::from_utf8_lossy(data);
    let clean = bigit_markdown::sanitize_html(&html);
    bigit_markdown_fuzz::assert_safe(&clean);
});
