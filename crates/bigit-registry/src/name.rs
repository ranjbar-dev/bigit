//! Repository names and tags.
//!
//! A repository name is `<project full_path>` or `<project full_path>/<image>` where the
//! image part has at most three segments (REGISTRY.md "Naming"). The whole name must match
//! the OCI distribution grammar
//! `[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*`; the project
//! is the longest prefix that names a project, so the database resolves
//! [`candidates`] in order.

/// Longest accepted repository name (OCI recommends at most 255 characters together with
/// the host name; BiGit project paths are at most 703).
pub const MAX_NAME: usize = 255;
/// Most image-name segments after the project path.
pub const MAX_IMAGE_SEGMENTS: usize = 3;
/// Most project path segments (ten namespace levels plus the project).
const MAX_PROJECT_SEGMENTS: usize = 11;

/// One OCI path component: alphanumeric runs joined by `.`, `_`, `__` or one or more `-`.
fn component(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !alnum(b[0]) || !alnum(b[b.len() - 1]) {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if alnum(b[i]) {
            i += 1;
            continue;
        }
        // A separator run between two alphanumeric runs.
        let start = i;
        while i < b.len() && !alnum(b[i]) {
            i += 1;
        }
        let sep = &b[start..i];
        let ok = sep == b"." || sep == b"_" || sep == b"__" || sep.iter().all(|&c| c == b'-');
        if !ok {
            return false;
        }
    }
    true
}

fn alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

/// Whether `name` is a valid repository name with at least a two-segment project path.
pub fn valid(name: &str) -> bool {
    let count = name.split('/').count();
    name.len() <= MAX_NAME
        && (2..=MAX_PROJECT_SEGMENTS + MAX_IMAGE_SEGMENTS).contains(&count)
        && name.split('/').all(component)
}

/// The ways to split a valid `name` into `(project path, image name)`, longest project
/// path first. The image name is empty when the repository is the project's own.
pub fn candidates(name: &str) -> Vec<(&str, &str)> {
    if !valid(name) {
        return Vec::new();
    }
    let cuts: Vec<usize> = name
        .match_indices('/')
        .map(|(i, _)| i)
        .chain([name.len()])
        .collect();
    let segments = cuts.len();
    let mut out = Vec::with_capacity(MAX_IMAGE_SEGMENTS + 1);
    for image_segments in 0..=MAX_IMAGE_SEGMENTS {
        let project_segments = segments.saturating_sub(image_segments);
        if !(2..=MAX_PROJECT_SEGMENTS).contains(&project_segments) || image_segments >= segments {
            continue;
        }
        let end = cuts[project_segments - 1];
        let image = if end == name.len() {
            ""
        } else {
            &name[end + 1..]
        };
        out.push((&name[..end], image));
    }
    out
}

/// The full repository name of `image` in the project at `project_path`.
pub fn join(project_path: &str, image: &str) -> String {
    if image.is_empty() {
        project_path.to_owned()
    } else {
        format!("{project_path}/{image}")
    }
}

/// Whether `tag` matches `[a-zA-Z0-9_][a-zA-Z0-9._-]{0,127}`.
pub fn valid_tag(tag: &str) -> bool {
    let b = tag.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar() {
        for ok in [
            "team/api",
            "team/sub/api/web",
            "a/b",
            "a0/b.c",
            "a/b__c",
            "a/b---c",
            "group/project/one/two/three",
        ] {
            assert!(valid(ok), "{ok}");
        }
        for bad in [
            "",
            "api",
            "Team/api",
            "team//api",
            "team/api/",
            "/team/api",
            "team/-api",
            "team/api-",
            "team/a..b",
            "team/a___b",
            "team/a._b",
            "team/../x",
            "team/a b",
            &format!("team/{}", "a".repeat(260)),
        ] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn longest_project_first() {
        assert_eq!(
            candidates("team/sub/api/web"),
            vec![
                ("team/sub/api/web", ""),
                ("team/sub/api", "web"),
                ("team/sub", "api/web"),
            ]
        );
        assert_eq!(candidates("team/api"), vec![("team/api", "")]);
        assert_eq!(
            candidates("g/p/a/b/c"),
            vec![
                ("g/p/a/b/c", ""),
                ("g/p/a/b", "c"),
                ("g/p/a", "b/c"),
                ("g/p", "a/b/c")
            ]
        );
        assert!(candidates("Bad/Name").is_empty());
        assert_eq!(join("team/api", ""), "team/api");
        assert_eq!(join("team/api", "web"), "team/api/web");
    }

    #[test]
    fn tags() {
        for ok in ["latest", "v1.0.0", "_x", "A-b_c.d", &"a".repeat(128)] {
            assert!(valid_tag(ok), "{ok}");
        }
        for bad in ["", ".x", "-x", "a/b", "a:b", &"a".repeat(129), "sha256:abc"] {
            assert!(!valid_tag(bad), "{bad}");
        }
    }
}
