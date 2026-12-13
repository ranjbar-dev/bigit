//! Ref names and protection rules use Git's case-sensitive byte ordering.
pub const ZERO: &str = "0000000000000000000000000000000000000000";

pub fn oid(id: &str) -> bool {
    id.len() == 40
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn valid(name: &str, pattern: bool) -> bool {
    (1..=255).contains(&name.len())
        && !matches!(name, "@" | "HEAD")
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && name
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.') && !s.ends_with(".lock"))
        && name.chars().all(|c| {
            !c.is_control()
                && !matches!(c, ' ' | '~' | '^' | ':' | '?' | '[' | '\\')
                && (pattern || c != '*')
        })
}

pub fn parse(reference: &str) -> Option<(&'static str, &str)> {
    let (kind, name) = if let Some(name) = reference.strip_prefix("refs/heads/") {
        ("branch", name)
    } else {
        ("tag", reference.strip_prefix("refs/tags/")?)
    };
    valid(name, false).then_some((kind, name))
}

/// A star can span path separators. No regular expression engine or recursive
/// backtracking is involved, even when patterns contain consecutive stars.
pub fn matches(pattern: &str, name: &str) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return pattern == name;
    };
    let Some(mut rest) = name.strip_prefix(prefix) else {
        return false;
    };
    let mut pieces = suffix.split('*');
    let Some(last) = pieces.next_back() else {
        return false;
    };
    let Some(middle) = rest.strip_suffix(last) else {
        return false;
    };
    rest = middle;
    for piece in pieces {
        let Some((_, tail)) = rest.split_once(piece) else {
            return false;
        };
        rest = tail;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_refs_and_patterns() {
        for name in [
            "", "HEAD", "@", "-foo", "a//b", "a..b", "a/.b", "a/b.lock", "a:b", "a^", "a~1", "a*",
            "a b", "a@{x", "a\\b", "a\n",
        ] {
            assert!(!valid(name, false), "{name}");
        }
        assert_eq!(
            parse("refs/heads/feature/one"),
            Some(("branch", "feature/one"))
        );
        assert!(parse("refs/replace/one").is_none());
        assert!(matches("*", "release/sub/v1"));
        assert!(matches("r*e**/*1", "release/sub/v1"));
        assert!(!matches("v1*1", "v1"));
        assert!(!matches("release/*", "Release/one"));
        assert!(matches("v*", "v"));
    }
}
