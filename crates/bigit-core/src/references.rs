//! GitLab's "directly addressed" rule: mentions that open a text (`@a, @b please…`).
//!
//! Reference and mention extraction itself lives in `bigit-markdown` (`extract`), which
//! parses the Markdown and skips code; this helper only decides which of those mentions
//! open the text. Callers intersect the result with the extracted mentions, so mentions
//! inside code never count.

fn username_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Lowercase usernames at the start of the first non-empty line, before any other text.
pub fn directly_addressed(markdown: &str) -> Vec<String> {
    let Some(line) = markdown.lines().find(|l| !l.trim().is_empty()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    let mut rest = line.trim_start();
    while let Some(after) = rest.strip_prefix('@') {
        let len = after
            .find(|c: char| !username_char(c))
            .unwrap_or(after.len());
        let name = &after[..len];
        if name.is_empty() || !name.as_bytes()[0].is_ascii_alphanumeric() || name.len() > 63 {
            break;
        }
        let name = name.to_ascii_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
        rest = after[len..].trim_start_matches(|c: char| c == ',' || c.is_whitespace());
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_mentions() {
        assert_eq!(directly_addressed("@Alice please look, cc @bob"), ["alice"]);
        assert_eq!(directly_addressed("\n  @a, @b @a can you?\n@c"), ["a", "b"]);
        assert!(directly_addressed("hi @carol").is_empty());
        assert!(directly_addressed("@-bad").is_empty());
        assert!(directly_addressed("").is_empty());
    }
}
