//! GitLab-style reference scanning (`#1`, `!2`, `@user`, `group/project#3`, commit SHAs).
//!
//! The scanner is hand-written around a few anchored, bounded regular expressions from the
//! `regex` crate (linear time, no backtracking). Candidates only start at a position whose
//! preceding character is a word boundary, so `foo#1`, `a@b` and URL fragments never match.

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

/// Maximum length of a username (matches the account rules in `bigit-mail`).
const MAX_USERNAME: usize = 63;

/// A reference candidate found in Markdown text.
///
/// Project paths and usernames are normalised to ASCII lowercase (paths in BiGit are
/// lowercase and usernames compare case-insensitively); commit SHAs are lowercase hex.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reference {
    /// `#123` (current project) or `group/project#123`.
    Issue {
        /// Full project path, or `None` for the project the text belongs to.
        project: Option<String>,
        /// Project-scoped issue number (`iid`), always `>= 1`.
        iid: i64,
    },
    /// `!45` (current project) or `group/project!45`.
    MergeRequest {
        /// Full project path, or `None` for the project the text belongs to.
        project: Option<String>,
        /// Project-scoped merge request number (`iid`), always `>= 1`.
        iid: i64,
    },
    /// A 7–40 character hex SHA (current project) or `group/project@sha`.
    Commit {
        /// Full project path, or `None` for the project the text belongs to.
        project: Option<String>,
        /// Lowercase hex, possibly abbreviated; the caller resolves it to a full commit.
        sha: String,
    },
    /// `@username`.
    Mention {
        /// Lowercase username.
        username: String,
    },
}

impl Reference {
    /// The value used for the rendered link's `data-reference-type` attribute.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Issue { .. } => "issue",
            Self::MergeRequest { .. } => "merge_request",
            Self::Commit { .. } => "commit",
            Self::Mention { .. } => "user",
        }
    }

    pub(crate) fn css_class(&self) -> &'static str {
        match self {
            Self::Issue { .. } => "gfm gfm-issue",
            Self::MergeRequest { .. } => "gfm gfm-merge_request",
            Self::Commit { .. } => "gfm gfm-commit",
            Self::Mention { .. } => "gfm gfm-project_member",
        }
    }
}

impl fmt::Display for Reference {
    /// Canonical textual form (`group/project#1`, `!2`, `@user`, `abcdef1`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = |f: &mut fmt::Formatter<'_>, p: &Option<String>| match p {
            Some(p) => f.write_str(p),
            None => Ok(()),
        };
        match self {
            Self::Issue { project, iid } => {
                prefix(f, project)?;
                write!(f, "#{iid}")
            }
            Self::MergeRequest { project, iid } => {
                prefix(f, project)?;
                write!(f, "!{iid}")
            }
            Self::Commit { project, sha } => match project {
                Some(p) => write!(f, "{p}@{sha}"),
                None => f.write_str(sha),
            },
            Self::Mention { username } => write!(f, "@{username}"),
        }
    }
}

/// One occurrence of a reference in a string (byte offsets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub start: usize,
    pub end: usize,
    pub reference: Reference,
}

// Project path: 2..=11 segments of `[A-Za-z0-9][A-Za-z0-9_-]{0,62}` (server paths are
// lowercase; matching is case-insensitive and the result is lowercased).
static PROJECT_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,62}(?:/[A-Za-z0-9][A-Za-z0-9_-]{0,62}){1,10}[#!@]")
        .expect("static regex")
});
static DIGITS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{1,19}").expect("static regex"));
static HEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9A-Fa-f]{7,40}").expect("static regex"));
static USERNAME: LazyLock<Regex> = LazyLock::new(|| {
    // One more than the limit so over-long runs can be rejected instead of truncated.
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}").expect("static regex")
});

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Characters that may not directly precede a reference. Non-ASCII characters are treated
/// as boundaries (GitLab's `\w` is ASCII-only).
fn boundary_before(bytes: &[u8], at: usize) -> bool {
    match at.checked_sub(1).map(|i| bytes[i]) {
        None => true,
        Some(b) => {
            !(is_word(b)
                || matches!(
                    b,
                    b'/' | b'-'
                        | b'.'
                        | b'@'
                        | b'#'
                        | b'!'
                        | b'&'
                        | b'='
                        | b'+'
                        | b'%'
                        | b'\\'
                        | b'~'
                        | b'$'
                        | b':'
                ))
        }
    }
}

fn boundary_after(bytes: &[u8], at: usize) -> bool {
    bytes.get(at).is_none_or(|&b| !is_word(b))
}

/// `#123` / `!123` digits at `at` (just after the sigil). Returns `(iid, end)`.
fn number_at(text: &str, at: usize) -> Option<(i64, usize)> {
    let m = DIGITS.find(&text[at..])?;
    let end = at + m.end();
    if !boundary_after(text.as_bytes(), end) {
        return None;
    }
    let iid: i64 = m.as_str().parse().ok()?;
    (iid >= 1).then_some((iid, end))
}

fn sha_at(text: &str, at: usize) -> Option<(String, usize)> {
    let m = HEX.find(&text[at..])?;
    let end = at + m.end();
    boundary_after(text.as_bytes(), end).then(|| (m.as_str().to_ascii_lowercase(), end))
}

/// Parse an issue reference (`#N` or `path#N`) starting exactly at `at`. Used by the
/// closing-pattern detector.
pub(crate) fn issue_at(text: &str, at: usize) -> Option<Found> {
    match parse_at(text, at) {
        Some(
            found @ Found {
                reference: Reference::Issue { .. },
                ..
            },
        ) => Some(found),
        _ => None,
    }
}

/// Try to parse a reference starting exactly at byte `at` (which must be an ASCII byte).
/// The boundary before `at` is the caller's responsibility.
fn parse_at(text: &str, at: usize) -> Option<Found> {
    let bytes = text.as_bytes();
    let first = *bytes.get(at)?;
    let found = |end, reference| {
        Some(Found {
            start: at,
            end,
            reference,
        })
    };
    match first {
        b'#' => {
            let (iid, end) = number_at(text, at + 1)?;
            found(end, Reference::Issue { project: None, iid })
        }
        b'!' => {
            let (iid, end) = number_at(text, at + 1)?;
            found(end, Reference::MergeRequest { project: None, iid })
        }
        b'@' => {
            let m = USERNAME.find(&text[at + 1..])?;
            if m.len() > MAX_USERNAME {
                return None;
            }
            let end = at + 1 + m.end();
            // `@host.example` and `@group/project` are not user mentions.
            match bytes.get(end) {
                Some(b'@' | b'/') => return None,
                Some(b'.')
                    if bytes
                        .get(end + 1)
                        .is_some_and(|b| b.is_ascii_alphanumeric()) =>
                {
                    return None;
                }
                _ => {}
            }
            found(
                end,
                Reference::Mention {
                    username: m.as_str().to_ascii_lowercase(),
                },
            )
        }
        b if b.is_ascii_alphanumeric() => {
            if let Some(m) = PROJECT_PREFIX.find(&text[at..]) {
                let sigil = at + m.end() - 1;
                let project = Some(text[at..sigil].to_ascii_lowercase());
                let parsed = match bytes[sigil] {
                    b'#' => number_at(text, sigil + 1)
                        .map(|(iid, end)| (end, Reference::Issue { project, iid })),
                    b'!' => number_at(text, sigil + 1)
                        .map(|(iid, end)| (end, Reference::MergeRequest { project, iid })),
                    _ => sha_at(text, sigil + 1)
                        .map(|(sha, end)| (end, Reference::Commit { project, sha })),
                };
                if let Some((end, reference)) = parsed {
                    return found(end, reference);
                }
            }
            let (sha, end) = sha_at(text, at)?;
            found(end, Reference::Commit { project: None, sha })
        }
        _ => None,
    }
}

/// Scan `text` for references, calling `f` for each non-overlapping occurrence in order.
pub(crate) fn scan(text: &str, mut f: impl FnMut(Found)) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let candidate = (b.is_ascii_alphanumeric() || matches!(b, b'#' | b'!' | b'@'))
            && boundary_before(bytes, i);
        if candidate && let Some(found) = parse_at(text, i) {
            i = found.end;
            f(found);
            continue;
        }
        // Skip the rest of a word so `abc123def` is not rescanned from every offset.
        if is_word(b) {
            while i < bytes.len() && is_word(bytes[i]) {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        scan(text, |f| {
            assert_eq!(
                &text[f.start..f.end].to_ascii_lowercase(),
                &f.reference.to_string()
            );
            out.push(f.reference.to_string());
        });
        out
    }

    #[test]
    fn local_references() {
        assert_eq!(refs("see #12, !3 and @Alice."), ["#12", "!3", "@alice"]);
        assert_eq!(refs("(#1) [!2] #3: #4."), ["#1", "!2", "#3", "#4"]);
    }

    #[test]
    fn cross_project_references() {
        assert_eq!(
            refs("group/sub/proj#7 g/p!8 g/p@ABCDEF1234"),
            ["group/sub/proj#7", "g/p!8", "g/p@abcdef1234"]
        );
    }

    #[test]
    fn word_boundaries() {
        assert!(refs("foo#1 bar!2 a@b x/#3 #0 #1a !b").is_empty());
        assert!(refs("alice@example.com @example.com @a/b @a@b").is_empty());
        assert!(refs("#99999999999999999999").is_empty());
    }

    #[test]
    fn commit_shas() {
        assert_eq!(
            refs("fixed in deadbee and 0123456789abcdef"),
            ["deadbee", "0123456789abcdef"]
        );
        assert!(refs("deadbe abcdefg 0123456789abcdef0123456789abcdef0123456789").is_empty());
        assert!(refs("v1-deadbeef x.deadbeef").is_empty());
    }

    #[test]
    fn usernames_are_bounded() {
        let long = format!("@{}", "a".repeat(64));
        assert!(refs(&long).is_empty());
        let ok = format!("@{}", "a".repeat(63));
        assert_eq!(refs(&ok).len(), 1);
        assert_eq!(refs("@bigit-bot implement"), ["@bigit-bot"]);
    }
}
