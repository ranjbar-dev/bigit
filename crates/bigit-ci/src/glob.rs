//! Path globs for `rules:changes` and `rules:exists`.
//!
//! The semantics are Ruby's `File.fnmatch?` with `FNM_PATHNAME | FNM_DOTMATCH |
//! FNM_EXTGLOB`, which GitLab uses:
//! - `*` matches any run of characters except `/` (dot files included);
//! - `?` matches one character except `/`;
//! - `**/` (at the start or after `/`) matches zero or more directories; `**` elsewhere is
//!   `*`;
//! - `[abc]`, `[a-z]`, `[!a]`/`[^a]` match one character (never `/`);
//! - `{a,b}` alternatives, nested;
//! - `\x` matches `x` literally.
//!
//! A glob is translated to an anchored regex for the linear-time `regex` crate, so matching
//! cannot backtrack catastrophically. Patterns are capped at [`MAX_GLOB_BYTES`] bytes and
//! [`MAX_GLOB_BRACE_DEPTH`] brace levels.

use regex::{Regex, RegexBuilder};
use thiserror::Error;

use crate::limits::{
    MAX_GLOB_BRACE_DEPTH, MAX_GLOB_BYTES, MAX_GLOB_COMPARISONS, REGEX_DFA_SIZE_LIMIT,
    REGEX_SIZE_LIMIT,
};

/// A glob that could not be compiled.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum GlobError {
    /// Empty pattern.
    #[error("the glob pattern is empty")]
    Empty,
    /// Longer than [`MAX_GLOB_BYTES`].
    #[error("the glob pattern is too long (maximum is {MAX_GLOB_BYTES} bytes)")]
    TooLong,
    /// Braces nested deeper than [`MAX_GLOB_BRACE_DEPTH`].
    #[error("the glob pattern nests braces too deeply (maximum is {MAX_GLOB_BRACE_DEPTH})")]
    TooDeep,
    /// The compiled pattern exceeded the regex size limits.
    #[error("the glob pattern is too complex")]
    TooComplex,
}

/// A compiled glob.
#[derive(Clone, Debug)]
pub struct Glob {
    source: String,
    matcher: Matcher,
}

#[derive(Clone, Debug)]
enum Matcher {
    Literal,
    Regex(Regex),
}

impl Glob {
    /// Compiles a glob.
    pub fn new(pattern: &str) -> Result<Self, GlobError> {
        if pattern.is_empty() {
            return Err(GlobError::Empty);
        }
        if pattern.len() > MAX_GLOB_BYTES {
            return Err(GlobError::TooLong);
        }
        if !pattern.contains(['*', '?', '[', '{', '\\']) {
            return Ok(Glob {
                source: pattern.to_owned(),
                matcher: Matcher::Literal,
            });
        }
        let chars: Vec<char> = pattern.chars().collect();
        let mut re = String::with_capacity(pattern.len() * 2 + 8);
        re.push_str("^(?s:");
        translate(&chars, false, 0, &mut re)?;
        re.push_str(")$");
        let regex = RegexBuilder::new(&re)
            .size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
            .build()
            .map_err(|_| GlobError::TooComplex)?;
        Ok(Glob {
            source: pattern.to_owned(),
            matcher: Matcher::Regex(regex),
        })
    }

    /// The pattern as written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether the pattern has no wildcard (it names one exact path).
    pub fn is_literal(&self) -> bool {
        matches!(self.matcher, Matcher::Literal)
    }

    /// Whether `path` (relative, `/`-separated) matches.
    pub fn is_match(&self, path: &str) -> bool {
        match &self.matcher {
            Matcher::Literal => self.source == path,
            Matcher::Regex(r) => r.is_match(path),
        }
    }
}

/// Finds the index of the `}` closing the `{` at `start`, honoring nesting and escapes.
fn brace_end(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Finds the index of the `]` closing the `[` at `start`.
fn bracket_end(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    if matches!(chars.get(i), Some('!' | '^')) {
        i += 1;
    }
    if chars.get(i) == Some(&']') {
        i += 1;
    }
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            ']' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn push_escaped(c: char, out: &mut String) {
    let mut buf = [0u8; 4];
    out.push_str(&regex::escape(c.encode_utf8(&mut buf)));
}

/// Translates `chars` into regex syntax. Inside braces, top-level commas become `|`.
fn translate(
    chars: &[char],
    in_brace: bool,
    depth: usize,
    out: &mut String,
) -> Result<(), GlobError> {
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    push_escaped(n, out);
                    i += 2;
                } else {
                    push_escaped('\\', out);
                    i += 1;
                }
                continue;
            }
            '*' => {
                let at_segment_start = i == 0 || matches!(chars[i - 1], '/' | '{' | ',');
                if chars.get(i + 1) == Some(&'*') {
                    let mut j = i;
                    while chars.get(j) == Some(&'*') {
                        j += 1;
                    }
                    if at_segment_start && chars.get(j) == Some(&'/') {
                        out.push_str("(?:[^/]*/)*");
                        i = j + 1;
                        continue;
                    }
                    out.push_str("[^/]*");
                    i = j;
                    continue;
                }
                out.push_str("[^/]*");
            }
            '?' => out.push_str("[^/]"),
            '[' => {
                if let Some(end) = bracket_end(chars, i) {
                    let mut j = i + 1;
                    let negate = matches!(chars.get(j), Some('!' | '^'));
                    if negate {
                        j += 1;
                    }
                    out.push_str(if negate { "[^/" } else { "[[" });
                    while j < end {
                        let mut ch = chars[j];
                        if ch == '\\' && j + 1 < end {
                            j += 1;
                            ch = chars[j];
                        }
                        if chars.get(j + 1) == Some(&'-') && j + 2 < end {
                            let mut hi = chars[j + 2];
                            let mut skip = 3;
                            if hi == '\\' && j + 3 < end {
                                hi = chars[j + 3];
                                skip = 4;
                            }
                            if hi >= ch {
                                push_escaped(ch, out);
                                out.push('-');
                                push_escaped(hi, out);
                            }
                            j += skip;
                            continue;
                        }
                        push_escaped(ch, out);
                        j += 1;
                    }
                    out.push_str(if negate { "]" } else { "]&&[^/]]" });
                    i = end + 1;
                    continue;
                }
                push_escaped('[', out);
            }
            '{' => {
                if let Some(end) = brace_end(chars, i) {
                    if depth + 1 > MAX_GLOB_BRACE_DEPTH {
                        return Err(GlobError::TooDeep);
                    }
                    out.push_str("(?:");
                    translate(&chars[i + 1..end], true, depth + 1, out)?;
                    out.push(')');
                    i = end + 1;
                    continue;
                }
                push_escaped('{', out);
            }
            ',' if in_brace => out.push('|'),
            c => push_escaped(c, out),
        }
        i += 1;
    }
    Ok(())
}

/// Whether any path matches any glob (GitLab's `rules:changes` check).
///
/// Like GitLab, when `paths × globs` exceeds [`MAX_GLOB_COMPARISONS`] the answer is `true`
/// (the job runs) rather than doing unbounded work.
pub fn any_match<S: AsRef<str>>(globs: &[Glob], paths: &[S]) -> bool {
    if globs.is_empty() || paths.is_empty() {
        return false;
    }
    if paths.len().saturating_mul(globs.len()) > MAX_GLOB_COMPARISONS {
        return true;
    }
    paths
        .iter()
        .any(|p| globs.iter().any(|g| g.is_match(p.as_ref())))
}

/// Whether a file matching `glob` exists among `paths` (GitLab's `rules:exists` check).
///
/// `paths` must be sorted (byte order) for the exact-path fast path. A literal pattern that
/// ends in `/` matches any file inside that directory. Exceeding
/// [`MAX_GLOB_COMPARISONS`] answers `true`, like GitLab.
pub fn exists_in<S: AsRef<str>>(paths: &[S], glob: &Glob) -> bool {
    if glob.is_literal() {
        let g = glob.source();
        let idx = paths.partition_point(|p| p.as_ref() < g);
        return match paths.get(idx) {
            Some(p) if g.ends_with('/') => p.as_ref().starts_with(g),
            Some(p) => p.as_ref() == g,
            None => false,
        };
    }
    if paths.len() > MAX_GLOB_COMPARISONS {
        return true;
    }
    paths.iter().any(|p| glob.is_match(p.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, path: &str) -> bool {
        Glob::new(p).unwrap().is_match(path)
    }

    #[test]
    fn fnmatch_table() {
        let cases: &[(&str, &str, bool)] = &[
            ("README.md", "README.md", true),
            ("README.md", "docs/README.md", false),
            ("*.md", "README.md", true),
            ("*.md", "docs/README.md", false),
            ("*.md", ".hidden.md", true),
            ("docs/*", "docs/a.md", true),
            ("docs/*", "docs/a/b.md", false),
            ("docs/**/*", "docs/a.md", true),
            ("docs/**/*", "docs/a/b/c.md", true),
            ("docs/**/*.md", "docs/a.md", true),
            ("docs/**/*.md", "docs/x/y/a.md", true),
            ("docs/**/*.md", "docs/x/y/a.txt", false),
            ("**/*.rs", "src/main.rs", true),
            ("**/*.rs", "main.rs", true),
            ("**/*.rs", "a/.b/c.rs", true),
            ("docs/**", "docs/a.md", true),
            ("docs/**", "docs/a/b.md", false),
            ("src/?.rs", "src/a.rs", true),
            ("src/?.rs", "src/ab.rs", false),
            ("src/?", "src//", false),
            ("[abc].txt", "b.txt", true),
            ("[abc].txt", "d.txt", false),
            ("[a-c].txt", "b.txt", true),
            ("[!a-c].txt", "d.txt", true),
            ("[!a-c].txt", "a.txt", false),
            ("[^a].txt", "b.txt", true),
            ("a[/]b", "a/b", false),
            ("{a,b}.txt", "a.txt", true),
            ("{a,b}.txt", "c.txt", false),
            ("src/{lib,bin/{x,y}}.rs", "src/bin/y.rs", true),
            ("src/{lib,bin/{x,y}}.rs", "src/lib.rs", true),
            ("src/{lib,bin/{x,y}}.rs", "src/bin.rs", false),
            ("{**/,}Dockerfile", "a/b/Dockerfile", true),
            ("{**/,}Dockerfile", "Dockerfile", true),
            ("a\\*b", "a*b", true),
            ("a\\*b", "axb", false),
            ("a.b", "axb", false),
            ("(x)+", "(x)+", true),
            ("[unclosed", "[unclosed", true),
            ("{unclosed", "{unclosed", true),
            ("a+b?", "a+bc", true),
            ("dir/", "dir/", true),
        ];
        for (p, path, want) in cases {
            assert_eq!(m(p, path), *want, "{p} vs {path}");
        }
    }

    #[test]
    fn errors() {
        assert_eq!(Glob::new("").unwrap_err(), GlobError::Empty);
        assert_eq!(
            Glob::new(&"a".repeat(MAX_GLOB_BYTES + 1)).unwrap_err(),
            GlobError::TooLong
        );
        let deep = format!("{}a{}", "{".repeat(20), "}".repeat(20));
        assert_eq!(Glob::new(&deep).unwrap_err(), GlobError::TooDeep);
    }

    #[test]
    fn pathological_globs_are_fast() {
        let g = Glob::new(&"*a".repeat(200)).unwrap();
        let path = "a".repeat(5000) + "b";
        let start = std::time::Instant::now();
        assert!(!g.is_match(&path));
        assert!(start.elapsed().as_secs() < 2);
    }

    #[test]
    fn exists_and_any() {
        let mut files = vec!["Cargo.toml", "src/main.rs", "docs/a/b.md", ".github/x.yml"];
        files.sort_unstable();
        let g = |p: &str| Glob::new(p).unwrap();
        assert!(exists_in(&files, &g("Cargo.toml")));
        assert!(!exists_in(&files, &g("Cargo.lock")));
        assert!(exists_in(&files, &g("docs/")));
        assert!(!exists_in(&files, &g("doc/")));
        assert!(exists_in(&files, &g("**/*.md")));
        assert!(exists_in(&files, &g(".github/*.yml")));
        assert!(any_match(&[g("src/**/*")], &files));
        assert!(!any_match(&[g("lib/**/*")], &files));
        let empty: [&str; 0] = [];
        assert!(!any_match(&[g("*")], &empty));
        let many: Vec<String> = (0..60_000).map(|i| format!("f{i}")).collect();
        assert!(
            any_match(&[g("nope")], &many),
            "over the limit counts as a change"
        );
    }
}
