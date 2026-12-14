//! Which files of a repository are indexed, and their language.

/// Files larger than this are not indexed (GitLab's default `elasticsearch_indexed_file_size_limit_kb`
/// is 1 MiB as well).
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// At most this many files per project.
pub const MAX_FILES: usize = 50_000;
/// At most this many bytes of text per project.
pub const MAX_PROJECT_BYTES: u64 = 512 * 1024 * 1024;
/// Paths longer than this are skipped.
pub const MAX_PATH: usize = 1024;

/// Directories whose content is generated or third-party.
const VENDORED: &[&str] = &[
    "node_modules",
    "vendor",
    "third_party",
    "third-party",
    ".git",
    "dist",
    "target",
    "bower_components",
    "__pycache__",
    ".yarn",
];

/// Whether a path (by name alone) is worth reading.
pub fn wanted_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_PATH {
        return false;
    }
    let mut segments = path.split('/');
    let name = segments.next_back().unwrap_or_default();
    if segments.any(|d| VENDORED.contains(&d)) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !(lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".map")
        || lower.ends_with(".lock")
        || lower == "package-lock.json"
        || lower == "pnpm-lock.yaml"
        || lower == "yarn.lock")
}

/// The text of a blob, or `None` for binary, non-UTF-8 or minified content.
pub fn text(bytes: &[u8]) -> Option<&str> {
    let head = &bytes[..bytes.len().min(8000)];
    if head.contains(&0) {
        return None;
    }
    let s = std::str::from_utf8(bytes).ok()?;
    // Minified or generated: very long lines on average.
    let lines = s.lines().count().max(1);
    if s.len() > 4096 && s.len() / lines > 500 {
        return None;
    }
    Some(s)
}

/// Lowercased extension without the dot (`rs`), or empty.
pub fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Lowercased file name.
pub fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or_default().to_lowercase()
}

/// Every directory containing the file: `a/b/c.rs` → `a`, `a/b`.
pub fn directories(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut end = 0;
    while let Some(i) = path[end..].find('/') {
        end += i;
        out.push(path[..end].to_lowercase());
        end += 1;
    }
    out
}

/// The language of a file, as shown by the repository language bar.
pub fn language(path: &str) -> Option<&'static str> {
    let name = file_name(path);
    match name.as_str() {
        "dockerfile" => return Some("Dockerfile"),
        "makefile" => return Some("Makefile"),
        _ => {}
    }
    Some(match extension(path).as_str() {
        "rs" => "Rust",
        "ts" | "tsx" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "go" => "Go",
        "py" => "Python",
        "java" => "Java",
        "c" | "h" => "C",
        "cc" | "cpp" | "hpp" => "C++",
        "cs" => "C#",
        "rb" => "Ruby",
        "php" => "PHP",
        "html" => "HTML",
        "css" => "CSS",
        "sh" => "Shell",
        "swift" => "Swift",
        "kt" => "Kotlin",
        "sql" => "SQL",
        "md" => "Markdown",
        "yml" | "yaml" => "YAML",
        "json" => "JSON",
        "toml" => "TOML",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(wanted_path("src/main.rs"));
        assert!(!wanted_path("web/node_modules/x/index.js"));
        assert!(!wanted_path("static/app.min.js"));
        assert!(!wanted_path("Cargo.lock"));
        assert!(!wanted_path(""));
        assert!(!wanted_path(&"a/".repeat(600)));
        assert_eq!(extension("a/b.tar.GZ"), "gz");
        assert_eq!(extension(".gitignore"), "");
        assert_eq!(extension("dir.d/file"), "");
        assert_eq!(file_name("A/README.md"), "readme.md");
        assert_eq!(directories("A/b/c.rs"), vec!["a", "a/b"]);
        assert!(directories("c.rs").is_empty());
        assert_eq!(language("x/Dockerfile"), Some("Dockerfile"));
        assert_eq!(language("x.tsx"), Some("TypeScript"));
        assert_eq!(language("x.bin"), None);
    }

    #[test]
    fn content() {
        assert_eq!(text(b"fn main() {}\n"), Some("fn main() {}\n"));
        assert_eq!(text(b"a\0b"), None);
        assert_eq!(text(&[0xff, 0xfe]), None);
        let minified = "x".repeat(10_000);
        assert_eq!(text(minified.as_bytes()), None);
    }
}
