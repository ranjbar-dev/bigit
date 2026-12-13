//! Expands arbitrary strings against variables with arbitrary values.
#![no_main]

use bigit_ci::Variable;
use bigit_ci::limits::MAX_EXPANDED_BYTES;
use bigit_ci::vars::{VariableSet, expand};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = src.splitn(3, '\n');
    let (a, b, input) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    let mut set = VariableSet::new();
    set.insert(Variable::new("A", a));
    set.insert(Variable::new("B", b));
    set.insert(Variable::new("R", a).raw());
    let out = expand(input, &set);
    assert!(out.len() <= MAX_EXPANDED_BYTES.max(input.len()));
});
