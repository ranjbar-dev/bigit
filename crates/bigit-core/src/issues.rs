//! Pure rules for issues, labels, milestones and notes: input validation, the planning
//! permission matrix, scoped-label exclusivity and the text of system notes.
//! Behaviour follows GitLab CE (issuable policies, `Label#scoped_label_key`, system note
//! service wording) re-implemented from the documented behaviour.

/// Issue, label and milestone titles (GitLab: 255 characters).
pub const TITLE_MAX: usize = 255;
/// Issue descriptions, milestone descriptions and note bodies, in bytes.
pub const MARKDOWN_MAX: usize = 100 * 1024;
/// Label descriptions, in characters.
pub const LABEL_DESCRIPTION_MAX: usize = 500;
/// Assignees per issue.
pub const ASSIGNEES_MAX: usize = 20;
/// Labels per request (add, remove or replace).
pub const LABELS_MAX: usize = 50;
/// Issues per bulk update.
pub const BULK_MAX: usize = 100;

// ---------------------------------------------------------------------------------------
// Permissions. `level` is the effective access level (0 for a signed-in non-member).

/// Guest+ members, or any signed-in user on an internal project, can read, create and
/// comment on issues (GitLab grants the same to non-members of internal projects).
pub fn can_read_issues(level: i16, internal: bool) -> bool {
    level >= 10 || internal
}

/// Confidential issues are visible only to Reporter+, the author and assignees.
pub fn can_read_issue(level: i16, internal: bool, confidential: bool, involved: bool) -> bool {
    can_read_issues(level, internal) && (!confidential || level >= 20 || involved)
}

/// Title, description, state and confidentiality: the author, an assignee or Reporter+.
pub fn can_update_issue(level: i16, involved: bool) -> bool {
    involved || level >= 20
}

/// Labels, milestones, assignees, due dates, bulk edits, label and milestone management.
pub fn can_admin_issues(level: i16) -> bool {
    level >= 20
}

/// Editing or deleting a user note: its author, or Maintainer+.
pub fn can_modify_note(level: i16, author: bool) -> bool {
    author || level >= 40
}

// ---------------------------------------------------------------------------------------
// Validation.

fn plain_line(s: &str, max: usize) -> bool {
    let count = s.chars().count();
    (1..=max).contains(&count) && s.trim() == s && !s.chars().any(char::is_control)
}

/// A title for an issue or milestone: 1–255 characters, no control characters, no
/// surrounding whitespace once trimmed. Returns the trimmed title.
pub fn title(s: &str) -> Option<&str> {
    let s = s.trim();
    plain_line(s, TITLE_MAX).then_some(s)
}

/// Markdown bodies are capped in bytes and may not contain NUL.
pub fn markdown(s: &str, allow_empty: bool) -> bool {
    s.len() <= MARKDOWN_MAX && !s.contains('\0') && (allow_empty || !s.trim().is_empty())
}

/// Label names: 1–255 characters, no control characters or commas (the list separator in
/// filters), no surrounding whitespace.
pub fn label_name(s: &str) -> Option<&str> {
    let s = s.trim();
    (plain_line(s, TITLE_MAX) && !s.contains(',')).then_some(s)
}

pub fn label_description(s: &str) -> bool {
    s.chars().count() <= LABEL_DESCRIPTION_MAX && !s.contains('\0')
}

/// `#rgb` or `#rrggbb`, normalised to lowercase `#rrggbb`.
pub fn label_color(s: &str) -> Option<String> {
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    match hex.len() {
        6 => Some(format!("#{hex}")),
        3 => Some(hex.chars().fold(String::from("#"), |mut out, c| {
            out.push(c);
            out.push(c);
            out
        })),
        _ => None,
    }
}

/// Dark text on light backgrounds and white text on dark ones (perceived brightness).
pub fn label_text_color(color: &str) -> &'static str {
    let channel = |i: usize| {
        color
            .get(i..i + 2)
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .unwrap_or(0)
    };
    let brightness = (channel(1) * 299 + channel(3) * 587 + channel(5) * 114) / 1000;
    if brightness > 186 {
        "#1f1e24"
    } else {
        "#ffffff"
    }
}

/// A calendar date `YYYY-MM-DD` between years 1900 and 9999.
pub fn date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| {
        s.get(r)
            .filter(|p| p.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|p| p.parse::<u32>().ok())
    };
    let (Some(y), Some(m), Some(d)) = (num(0..4), num(5..7), num(8..10)) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1900..=9999).contains(&y) && (1..=days).contains(&d)
}

/// Reaction names follow the emoji short-code alphabet (`thumbsup`, `+1`, `tada`).
pub fn emoji(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'+' | b'-')
        })
}

// ---------------------------------------------------------------------------------------
// Scoped labels.

/// The scope of a `key::value` label: everything before the last `::`.
pub fn scope_key(title: &str) -> Option<&str> {
    title.rfind("::").filter(|&i| i > 0).map(|i| &title[..i])
}

/// Apply label changes with scoped-label exclusivity. `current` and `add` hold
/// `(id, title)` pairs. Removals apply first; each added scoped label then replaces every
/// other label with the same scope, so of several added labels sharing a scope the last
/// one wins. Returns the resulting label ids in insertion order.
pub fn apply_labels(current: &[(i64, String)], add: &[(i64, String)], remove: &[i64]) -> Vec<i64> {
    let mut result: Vec<(i64, &str)> = current
        .iter()
        .filter(|(id, _)| !remove.contains(id))
        .map(|(id, t)| (*id, t.as_str()))
        .collect();
    for (id, title) in add {
        if let Some(key) = scope_key(title) {
            result.retain(|(other, t)| *other == *id || scope_key(t) != Some(key));
        }
        if !result.iter().any(|(other, _)| other == id) {
            result.push((*id, title));
        }
    }
    result.into_iter().map(|(id, _)| id).collect()
}

// ---------------------------------------------------------------------------------------
// System notes.

/// Backslash-escape Markdown punctuation so user text renders literally.
pub fn escape_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `~name`, or `~"name"` when the name is not a plain word.
pub fn label_reference(name: &str) -> String {
    if name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '?' | '&' | ':'))
        && !name.ends_with(':')
    {
        format!("~{name}")
    } else {
        format!("~\"{}\"", name.replace('"', "\\\""))
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { one.into() } else { many.into() }
}

fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// "added ~a ~b labels and removed ~c label"
pub fn labels_note(added: &[&str], removed: &[&str]) -> Option<String> {
    let refs = |names: &[&str]| {
        names
            .iter()
            .map(|n| label_reference(n))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!(
            "added {} {}",
            refs(added),
            plural(added.len(), "label", "labels")
        ));
    }
    if !removed.is_empty() {
        parts.push(format!(
            "removed {} {}",
            refs(removed),
            plural(removed.len(), "label", "labels")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// "assigned to @a and unassigned @b"
pub fn assignees_note(added: &[&str], removed: &[&str]) -> Option<String> {
    let mentions =
        |names: &[&str]| join(&names.iter().map(|n| format!("@{n}")).collect::<Vec<_>>());
    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!("assigned to {}", mentions(added)));
    }
    if !removed.is_empty() {
        parts.push(format!("unassigned {}", mentions(removed)));
    }
    (!parts.is_empty()).then(|| parts.join(" and "))
}

pub fn milestone_note(milestone: Option<&str>) -> String {
    match milestone {
        Some(title) => format!("changed milestone to %\"{}\"", escape_markdown(title)),
        None => "removed milestone".into(),
    }
}

pub fn title_note(old: &str, new: &str) -> String {
    format!(
        "changed title from **{}** to **{}**",
        escape_markdown(old),
        escape_markdown(new)
    )
}

pub fn due_date_note(date: Option<&str>) -> String {
    match date {
        Some(d) => format!("changed due date to {d}"),
        None => "removed due date".into(),
    }
}

pub fn confidential_note(confidential: bool) -> &'static str {
    if confidential {
        "made the issue confidential"
    } else {
        "made the issue visible to everyone"
    }
}

pub const DESCRIPTION_NOTE: &str = "changed the description";

/// "mentioned in issue #4" within a project, "mentioned in issue group/project#4" across.
pub fn cross_reference_note(kind: &str, path: Option<&str>, iid: i64) -> String {
    let (noun, sigil) = if kind == "mr" {
        ("merge request", '!')
    } else {
        ("issue", '#')
    };
    format!("mentioned in {noun} {}{sigil}{iid}", path.unwrap_or(""))
}

/// System note for a task-list toggle.
pub fn task_note(checked: bool) -> &'static str {
    if checked {
        "marked a checklist item as completed"
    } else {
        "marked a checklist item as incomplete"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_matrix() {
        for level in [0, 10, 20, 30, 40, 50] {
            assert_eq!(can_read_issues(level, false), level >= 10);
            assert!(can_read_issues(level, true));
            for involved in [false, true] {
                assert_eq!(
                    can_read_issue(level, false, true, involved),
                    level >= 20 || (level >= 10 && involved)
                );
                assert_eq!(
                    can_read_issue(level, true, true, involved),
                    level >= 20 || involved
                );
                assert_eq!(can_update_issue(level, involved), involved || level >= 20);
                assert_eq!(can_modify_note(level, involved), involved || level >= 40);
            }
            assert_eq!(can_admin_issues(level), level >= 20);
        }
        // Hidden projects stay hidden even for authors and assignees.
        assert!(!can_read_issue(0, false, false, true));
    }

    #[test]
    fn validation() {
        assert_eq!(title("  Fix it "), Some("Fix it"));
        for bad in ["", "   ", "a\u{0}b", "line\nbreak"] {
            assert!(title(bad).is_none(), "{bad:?}");
        }
        assert!(title(&"x".repeat(255)).is_some());
        assert!(title(&"x".repeat(256)).is_none());
        assert!(markdown("", true) && !markdown(" ", false) && !markdown("a\0", true));
        assert!(markdown(&"a".repeat(MARKDOWN_MAX), false));
        assert!(!markdown(&"a".repeat(MARKDOWN_MAX + 1), false));
        assert_eq!(label_name(" priority::high "), Some("priority::high"));
        assert!(label_name("a,b").is_none() && label_name("").is_none());
        assert_eq!(label_color("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(label_color("#1F75CB").as_deref(), Some("#1f75cb"));
        for bad in ["red", "#12345", "#ggg", "123456", "#1234567"] {
            assert!(label_color(bad).is_none(), "{bad}");
        }
        assert_eq!(label_text_color("#ffffff"), "#1f1e24");
        assert_eq!(label_text_color("#1f75cb"), "#ffffff");
        for good in ["2026-12-13", "2024-02-29", "1900-01-01"] {
            assert!(date(good), "{good}");
        }
        for bad in [
            "2025-02-29",
            "2026-13-01",
            "2026-1-01",
            "26-12-13",
            "2026-12-32",
            "x",
        ] {
            assert!(!date(bad), "{bad}");
        }
        assert!(emoji("thumbsup") && emoji("+1") && !emoji("Thumbs") && !emoji(""));
        assert!(!emoji("a b") && !emoji(&"a".repeat(65)));
    }

    #[test]
    fn scoped_labels_are_exclusive() {
        assert_eq!(scope_key("priority::high"), Some("priority"));
        assert_eq!(scope_key("a::b::c"), Some("a::b"));
        assert_eq!(scope_key("::x"), None);
        assert_eq!(scope_key("plain"), None);
        let current = vec![
            (1, "priority::low".to_string()),
            (2, "bug".to_string()),
            (3, "team::a::x".to_string()),
        ];
        // Adding a label of the same scope replaces the old one.
        assert_eq!(
            apply_labels(&current, &[(4, "priority::high".into())], &[]),
            vec![2, 3, 4]
        );
        // Nested scopes use the last separator.
        assert_eq!(
            apply_labels(&current, &[(5, "team::a::y".into())], &[]),
            vec![1, 2, 5]
        );
        assert_eq!(
            apply_labels(&current, &[(6, "team::b".into())], &[]),
            vec![1, 2, 3, 6]
        );
        // Of two added labels with one scope, the last wins; removals apply first.
        assert_eq!(
            apply_labels(
                &current,
                &[(4, "priority::high".into()), (7, "priority::medium".into())],
                &[2]
            ),
            vec![3, 7]
        );
        // Re-adding an existing label is a no-op.
        assert_eq!(
            apply_labels(&current, &[(1, "priority::low".into())], &[]),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn system_note_text() {
        assert_eq!(
            labels_note(&["bug", "needs review"], &["priority::low"]).unwrap(),
            "added ~bug ~\"needs review\" labels and removed ~priority::low label"
        );
        assert!(labels_note(&[], &[]).is_none());
        assert_eq!(
            assignees_note(&["a", "b", "c"], &["d"]).unwrap(),
            "assigned to @a, @b and @c and unassigned @d"
        );
        assert_eq!(
            milestone_note(Some("v1.0")),
            "changed milestone to %\"v1\\.0\""
        );
        assert_eq!(milestone_note(None), "removed milestone");
        assert_eq!(
            title_note("a*b", "[x](y)"),
            "changed title from **a\\*b** to **\\[x\\]\\(y\\)**"
        );
        assert_eq!(
            due_date_note(Some("2026-12-31")),
            "changed due date to 2026-12-31"
        );
        assert_eq!(
            cross_reference_note("issue", None, 4),
            "mentioned in issue #4"
        );
        assert_eq!(
            cross_reference_note("mr", Some("g/p"), 2),
            "mentioned in merge request g/p!2"
        );
    }
}
