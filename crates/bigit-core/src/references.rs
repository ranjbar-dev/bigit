//! Extraction of `@user` mentions and `#123` / `group/project#123` / `!45` references from
//! Markdown, for to-dos and cross-reference system notes.
//!
//! This is a deliberately small scanner: it skips fenced code blocks and inline code spans
//! and requires word boundaries around every reference. `extract` is the only entry point,
//! so it can be swapped for the reference extractor of `bigit-markdown` in one place.

/// Cap per kind so a single body cannot fan out into unbounded work.
pub const MAX_PER_KIND: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// Full project path for cross-project references, `None` within the same project.
    pub project: Option<String>,
    pub iid: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct References {
    /// Mentioned usernames, in order of first appearance, de-duplicated (case-insensitive).
    pub users: Vec<String>,
    /// Whether the text starts with a mention (GitLab's "directly addressed").
    pub directly_addressed: Vec<String>,
    pub issues: Vec<Reference>,
    pub merge_requests: Vec<Reference>,
}

fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}
fn path_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '/')
}
/// Characters after which a reference may start.
fn boundary(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | '[' | '{' | ',' | ';' | '"' | '\'' | '>' | '*' | '|'
                )
        }
    }
}

fn valid_project_path(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    (2..=11).contains(&segments.len())
        && segments.iter().all(|s| {
            (1..=63).contains(&s.len())
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

/// Remove inline code spans (backtick runs of equal length) from a line.
fn strip_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let fence = &line[i..i + run];
            if let Some(end) = line[i + run..].find(fence) {
                out.push(' ');
                i += run + end + run;
                continue;
            }
            out.push_str(fence);
            i += run;
            continue;
        }
        let c = line[i..].chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn push_unique(list: &mut Vec<Reference>, r: Reference) {
    if list.len() < MAX_PER_KIND && !list.contains(&r) {
        list.push(r);
    }
}

/// Mentions that open the text (`@a, @b please…`), GitLab's "directly addressed".
fn leading_mentions(line: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix('@') {
        let len = after
            .find(|c: char| !username_char(c))
            .unwrap_or(after.len());
        let name = &after[..len];
        if name.is_empty() || !name.as_bytes()[0].is_ascii_alphanumeric() || len > 63 {
            break;
        }
        names.push(name.to_owned());
        rest = after[len..].trim_start_matches(|c: char| c == ',' || c.is_whitespace());
    }
    names
}

fn scan(text: &str, refs: &mut References) {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let before = if i == 0 { None } else { Some(chars[i - 1]) };
        match c {
            '@' if boundary(before) => {
                let start = i + 1;
                let mut end = start;
                while end < chars.len() && username_char(chars[end]) && end - start < 63 {
                    end += 1;
                }
                let next = chars.get(end).copied();
                if end > start
                    && chars[start].is_ascii_alphanumeric()
                    && !next.is_some_and(|n| username_char(n) || n == '@')
                {
                    let name: String = chars[start..end].iter().collect();
                    if !refs.users.iter().any(|u| u.eq_ignore_ascii_case(&name))
                        && refs.users.len() < MAX_PER_KIND
                    {
                        refs.users.push(name);
                    }
                }
                i = end.max(i + 1);
            }
            '#' | '!' => {
                // Walk back over a project path, if any.
                let mut start = i;
                while start > 0 && path_char(chars[start - 1]) {
                    start -= 1;
                }
                let path: String = chars[start..i].iter().collect();
                let prefix_ok = boundary(if start == 0 {
                    None
                } else {
                    Some(chars[start - 1])
                });
                let mut end = i + 1;
                while end < chars.len() && chars[end].is_ascii_digit() && end - i <= 18 {
                    end += 1;
                }
                let digits: String = chars[i + 1..end].iter().collect();
                let next = chars.get(end).copied();
                let terminated = !next.is_some_and(|n| n.is_alphanumeric() || n == '_');
                let project = if path.is_empty() {
                    Some(None)
                } else if valid_project_path(&path) {
                    Some(Some(path))
                } else {
                    None
                };
                if let (true, true, Some(project), Ok(iid)) =
                    (prefix_ok, terminated, project, digits.parse::<i64>())
                    && iid > 0
                    && !digits.starts_with('0')
                {
                    let r = Reference { project, iid };
                    if c == '#' {
                        push_unique(&mut refs.issues, r);
                    } else {
                        push_unique(&mut refs.merge_requests, r);
                    }
                }
                i = end;
            }
            _ => i += 1,
        }
    }
}

/// Extract mentions and references from Markdown, ignoring code.
pub fn extract(markdown: &str) -> References {
    let mut refs = References::default();
    let mut fence: Option<(char, usize)> = None;
    let mut first = true;
    let mut leading = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let marker = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'));
        if let Some(m) = marker.filter(|_| indent <= 3) {
            let run = trimmed.chars().take_while(|&c| c == m).count();
            if run >= 3 {
                match fence {
                    None => fence = Some((m, run)),
                    Some((open, len))
                        if open == m && run >= len && trimmed[run..].trim().is_empty() =>
                    {
                        fence = None
                    }
                    _ => {}
                }
                first = false;
                continue;
            }
        }
        if fence.is_some() || (indent >= 4 && !trimmed.is_empty()) {
            first = false;
            continue;
        }
        let line = strip_code_spans(line);
        if first && !trimmed.is_empty() {
            leading = leading_mentions(&line);
            first = false;
        }
        scan(&line, &mut refs);
    }
    refs.directly_addressed = leading
        .into_iter()
        .filter_map(|n| {
            refs.users
                .iter()
                .find(|u| u.eq_ignore_ascii_case(&n))
                .cloned()
        })
        .fold(Vec::new(), |mut out, n| {
            if !out.contains(&n) {
                out.push(n);
            }
            out
        });
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(project: Option<&str>, iid: i64) -> Reference {
        Reference {
            project: project.map(String::from),
            iid,
        }
    }

    #[test]
    fn mentions() {
        let r = extract("@alice please look, cc @Bob and @bob, mail me at x@example.com");
        assert_eq!(r.users, vec!["alice", "Bob"]);
        assert_eq!(r.directly_addressed, vec!["alice"]);
        let r = extract("\n  @a, @b @a can you?\n@c");
        assert_eq!(r.directly_addressed, vec!["a", "b"]);
        assert_eq!(r.users, vec!["a", "b", "c"]);
        let r = extract("hi @carol-1_x. and @-bad @@double");
        assert_eq!(r.users, vec!["carol-1_x"]);
        assert!(r.directly_addressed.is_empty());
        assert!(
            extract("`@code` and\n```\n@fenced\n```\n    @indented")
                .users
                .is_empty()
        );
    }

    #[test]
    fn issue_and_mr_references() {
        let r =
            extract("Fixes #12, see team/app#3 and (!7). Not #0, #01, x#4, #5a, https://h/a/b#6");
        assert_eq!(r.issues, vec![issue(None, 12), issue(Some("team/app"), 3)]);
        assert_eq!(r.merge_requests, vec![issue(None, 7)]);
        let r = extract("dup #1 #1 group/sub/proj#2 solo#3 Team/App#4 /a/b#5");
        assert_eq!(
            r.issues,
            vec![issue(None, 1), issue(Some("group/sub/proj"), 2)]
        );
        assert!(extract("~~~\n#1\n~~~\n`#2`").issues.is_empty());
        // Unclosed fences hide everything after them.
        assert!(extract("```\n#1").issues.is_empty());
    }

    #[test]
    fn bounded() {
        let text: String = (1..=200).map(|n| format!("#{n} @u{n} ")).collect();
        let r = extract(&text);
        assert_eq!(r.issues.len(), MAX_PER_KIND);
        assert_eq!(r.users.len(), MAX_PER_KIND);
        assert!(extract(&format!("#{}", "9".repeat(30))).issues.is_empty());
    }
}
