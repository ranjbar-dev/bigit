//! Issue closing patterns ("Closes #1", "Fixes group/project#2").
//!
//! Ported from GitLab CE's default `issue_closing_pattern` (MIT; the keyword alternation
//! is adapted from it, see THIRD_PARTY_NOTICES.md):
//! a closing keyword (`close`, `closes`, `closed`, `closing`, `fix`, `fixes`, `fixed`,
//! `fixing`, `resolve`, `resolves`, `resolved`, `resolving`, `implement`, `implements`,
//! `implemented`, `implementing`; first letter in either case), an optional colon, one or
//! more spaces, then a list of issue references separated by commas and/or `and`, each
//! optionally preceded by `issue`/`issues`. Only issues can be closed; merge request
//! references after a keyword are ignored, as in GitLab.

use std::sync::LazyLock;

use regex::Regex;

use crate::refs::{self, Reference};

static KEYWORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:[Cc]los(?:e[sd]?|ing)|[Ff]ix(?:e[sd]|ing)?|[Rr]esolv(?:e[sd]?|ing)|[Ii]mplement(?:s|ed|ing)?):? +",
    )
    .expect("static regex")
});
static ISSUES_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^issues? +").expect("static regex"));
static SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?: *,? +and +| *,? *)").expect("static regex"));

/// Push every issue that `text` says it closes onto `out`.
pub(crate) fn scan(text: &str, mut out: impl FnMut(Reference)) {
    for keyword in KEYWORD.find_iter(text) {
        let mut at = keyword.end();
        loop {
            if let Some(m) = ISSUES_WORD.find(&text[at..]) {
                at += m.end();
            }
            let Some(found) = refs::issue_at(text, at) else {
                break;
            };
            out(found.reference);
            at = found.end;
            match SEPARATOR.find(&text[at..]) {
                Some(m) => at += m.end(),
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closes(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        scan(text, |r| out.push(r.to_string()));
        out
    }

    #[test]
    fn keywords() {
        assert_eq!(closes("Closes #1"), ["#1"]);
        assert_eq!(closes("fixes: #2"), ["#2"]);
        assert_eq!(closes("Resolved group/proj#3"), ["group/proj#3"]);
        assert_eq!(closes("implementing issue #4"), ["#4"]);
        assert_eq!(
            closes("This closes issues #5, #6 and #7, g/p#8"),
            ["#5", "#6", "#7", "g/p#8"]
        );
    }

    #[test]
    fn non_matches() {
        assert!(closes("Prefixes #1").is_empty());
        assert!(closes("Closes!1").is_empty());
        assert!(closes("Resolves !3").is_empty());
        assert!(closes("Closes:#1").is_empty());
        assert!(closes("CLOSES #1").is_empty());
        assert!(closes("Closes the #1").is_empty());
        assert!(closes("Relates to #1").is_empty());
    }
}
