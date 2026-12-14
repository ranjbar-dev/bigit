//! Wiki page names (WIKI-1), following GitLab: a page lives at `<slug>.md` in the wiki
//! repository, the slug is its title with spaces turned into hyphens, `/` separates
//! directories, and the title shown is the last segment with hyphens turned back into
//! spaces. `home` is the wiki's start page and `_sidebar` its custom sidebar.
//!
//! Slugs are validated strictly because they become repository paths: no empty, `.`- or
//! `..`-like or hidden segments, no control or reserved characters, and nothing under
//! `uploads/`, where attachments live.

/// The wiki repository's branch.
pub const BRANCH: &str = "main";
/// Longest slug in bytes.
pub const MAX_SLUG: usize = 1024;
/// Deepest directory nesting.
pub const MAX_DEPTH: usize = 20;
/// Largest page content.
pub const MAX_CONTENT: usize = 1024 * 1024;
/// The start page.
pub const HOME: &str = "home";
/// The custom sidebar page.
pub const SIDEBAR: &str = "_sidebar";
/// Attachments directory (not pages).
pub const UPLOADS: &str = "uploads";

fn segment_ok(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 255
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && !segment.ends_with(' ')
        && !segment.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '%' | '[' | ']'
                )
        })
}

/// A valid page slug (`dir/sub/Page-name`, no extension).
pub fn valid_slug(slug: &str) -> bool {
    let segments: Vec<&str> = slug.split('/').collect();
    !slug.is_empty()
        && slug.len() <= MAX_SLUG
        && segments.len() <= MAX_DEPTH
        && segments.iter().all(|s| segment_ok(s) && !s.contains(' '))
        && !segments[0].eq_ignore_ascii_case(UPLOADS)
        && !segments
            .last()
            .is_some_and(|s| s.to_ascii_lowercase().ends_with(".md"))
}

/// The slug for a page title: surrounding whitespace trimmed, runs of whitespace inside
/// each segment become one hyphen. `None` when the result is not a valid slug.
pub fn slug_from_title(title: &str) -> Option<String> {
    let title = title.trim();
    let slug = title
        .split('/')
        .map(|segment| segment.split_whitespace().collect::<Vec<_>>().join("-"))
        .collect::<Vec<_>>()
        .join("/");
    valid_slug(&slug).then_some(slug)
}

/// The title shown for a slug: its last segment with hyphens as spaces.
pub fn title_of(slug: &str) -> String {
    slug.rsplit('/').next().unwrap_or(slug).replace('-', " ")
}

/// The directory of a slug (`""` at the root).
pub fn directory_of(slug: &str) -> &str {
    slug.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The repository path of a page.
pub fn file_path(slug: &str) -> String {
    format!("{slug}.md")
}

/// The slug of a repository path, if it is a page (`*.md` outside `uploads/`).
pub fn slug_of_path(path: &str) -> Option<&str> {
    let slug = path.strip_suffix(".md")?;
    valid_slug(slug).then_some(slug)
}

/// Whether a path pushed to a wiki repository is allowed: pages (`*.md` with valid
/// slugs) and attachments (`uploads/<32 lowercase hex>/<name>`).
pub fn pushable_path(path: &str) -> bool {
    if slug_of_path(path).is_some() {
        return true;
    }
    let mut parts = path.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(UPLOADS), Some(secret), Some(name), None) => {
            secret.len() == 32
                && secret
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && segment_ok(name)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_slugs_round_trip() {
        assert_eq!(
            slug_from_title("Getting  started").as_deref(),
            Some("Getting-started")
        );
        assert_eq!(
            slug_from_title(" docs/How to ").as_deref(),
            Some("docs/How-to")
        );
        assert_eq!(title_of("docs/How-to"), "How to");
        assert_eq!(directory_of("docs/sub/How-to"), "docs/sub");
        assert_eq!(directory_of("home"), "");
        assert_eq!(file_path("docs/How-to"), "docs/How-to.md");
        assert_eq!(slug_of_path("docs/How-to.md"), Some("docs/How-to"));
        assert!(valid_slug(HOME) && valid_slug(SIDEBAR));
    }

    #[test]
    fn hostile_slugs_are_refused() {
        for slug in [
            "",
            "/a",
            "a/",
            "a//b",
            "..",
            "../x",
            "a/../b",
            "./a",
            ".git/config",
            ".hidden",
            "a/.b",
            "uploads/x",
            "Uploads/x",
            "a\\b",
            "a:b",
            "a\u{0}b",
            "a\nb",
            "a b",
            "x.md",
            "a%2e%2e",
            "a#b",
            "a?b",
            "trailing.",
            "[[x]]",
        ] {
            assert!(!valid_slug(slug), "{slug:?}");
        }
        assert!(!valid_slug(&vec!["a"; MAX_DEPTH + 1].join("/")));
        assert!(valid_slug(&vec!["a"; MAX_DEPTH].join("/")));
        assert!(!valid_slug(&"x".repeat(MAX_SLUG + 1)));
        assert_eq!(slug_from_title("../etc/passwd"), None);
        assert_eq!(slug_from_title("   "), None);
    }

    #[test]
    fn pushed_paths_are_pages_or_attachments() {
        assert!(pushable_path("home.md"));
        assert!(pushable_path("a/b/c.md"));
        assert!(pushable_path(
            "uploads/0123456789abcdef0123456789abcdef/shot.png"
        ));
        for path in [
            "README",
            "a/b.txt",
            ".gitattributes",
            "uploads/short/x.png",
            "uploads/0123456789abcdef0123456789abcdef/a/b.png",
            "uploads/0123456789ABCDEF0123456789abcdef/x.png",
            ".git/hooks/x.md",
        ] {
            assert!(!pushable_path(path), "{path}");
        }
    }
}
