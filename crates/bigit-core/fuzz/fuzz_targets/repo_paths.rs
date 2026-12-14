//! Paths and names that come from pushes and API input and end up as repository paths:
//! wiki page slugs and pushed wiki files (attachments), and ref names with protected-ref
//! patterns. Accepted paths must never escape their directory; pattern matching must agree
//! with a plain reference implementation.
//!
//! Input: `a \0 b` (lossy UTF-8).
#![no_main]

use bigit_core::{refs, wiki};
use libfuzzer_sys::fuzz_target;

/// No traversal, absolute, hidden, empty or Git-internal component; no control characters
/// or backslashes (Windows separators).
fn contained(path: &str) {
    assert!(!path.is_empty() && !path.starts_with('/'), "{path:?}");
    assert!(
        !path.contains('\\') && !path.chars().any(char::is_control),
        "{path:?}"
    );
    for segment in path.split('/') {
        assert!(!segment.is_empty(), "{path:?}");
        assert!(!segment.starts_with('.'), "{path:?}");
        assert!(!segment.eq_ignore_ascii_case(".git"), "{path:?}");
    }
}

/// `*` matches any (possibly empty) run of characters, everything else itself.
fn glob(pattern: &[char], name: &[char]) -> bool {
    let mut row = vec![false; name.len() + 1];
    row[0] = true;
    for &p in pattern {
        let mut next = vec![false; name.len() + 1];
        if p == '*' {
            let mut any = false;
            for j in 0..=name.len() {
                any |= row[j];
                next[j] = any;
            }
        } else {
            for j in 1..=name.len() {
                next[j] = row[j - 1] && name[j - 1] == p;
            }
        }
        row = next;
    }
    row[name.len()]
}

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (a, b) = text.split_once('\0').unwrap_or((&text, ""));

    if wiki::valid_slug(a) {
        contained(a);
        let path = wiki::file_path(a);
        contained(&path);
        assert_eq!(wiki::slug_of_path(&path), Some(a));
        assert!(wiki::pushable_path(&path));
        let _ = wiki::title_of(a);
        assert!(a.starts_with(wiki::directory_of(a)));
    }
    if let Some(slug) = wiki::slug_from_title(a) {
        assert!(wiki::valid_slug(&slug));
    }
    if wiki::pushable_path(a) {
        contained(a);
        assert!(a.ends_with(".md") || a.starts_with("uploads/"), "{a:?}");
    }

    if refs::valid(a, false) {
        assert!(!a.contains("..") && !a.contains('*'));
        assert_eq!(refs::parse(&format!("refs/heads/{a}")), Some(("branch", a)));
    }
    if (a.len() + b.len()) < 512 {
        let (p, n): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        assert_eq!(
            refs::matches(a, b),
            glob(&p, &n),
            "pattern {a:?} name {b:?}"
        );
    }
});
