//! Parses and evaluates arbitrary `rules:if` expressions.
#![no_main]

use std::collections::HashMap;

use bigit_ci::expr::Expression;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };
    // the first line feeds variable values, the rest is the expression
    let (vals, expr) = src.split_once('\n').unwrap_or(("", src));
    let vars: HashMap<String, String> = [
        ("A".to_owned(), vals.to_owned()),
        ("B".to_owned(), format!("/{vals}/")),
        ("EMPTY".to_owned(), String::new()),
    ]
    .into();
    if let Ok(e) = Expression::parse(expr) {
        e.evaluate(&vars);
        e.variables();
    }
});
