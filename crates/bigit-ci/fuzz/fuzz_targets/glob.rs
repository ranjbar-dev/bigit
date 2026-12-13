//! Compiles arbitrary `rules:changes`/`rules:exists` globs and matches them.
#![no_main]

use bigit_ci::glob::{Glob, exists_in};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(src) = std::str::from_utf8(data) else {
        return;
    };
    let (pattern, path) = src.split_once('\n').unwrap_or((src, "a/b.c"));
    if let Ok(g) = Glob::new(pattern) {
        g.is_match(path);
        let mut paths = vec![path.to_owned(), "a".to_owned(), "a/b/c.rs".to_owned()];
        paths.sort();
        exists_in(&paths, &g);
    }
});
