//! Names, versions and file names of the three package formats, and the strict percent
//! decoding of request path segments. Every check here is a whitelist; nothing a client
//! sends ever becomes part of a storage path (storage keys come from ids and digests).

/// Longest npm package name, scope included (npm's own limit).
pub const NPM_MAX_NAME: usize = 214;
/// Longest crate name (crates.io's limit).
pub const CRATE_MAX_NAME: usize = 64;
/// Longest version, generic name or file name.
pub const MAX_FIELD: usize = 255;

/// A scoped npm package name, `@scope/name`. BiGit only hosts scoped packages: the scope
/// names the top-level namespace that owns the package (docs/REGISTRY.md §2).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NpmName {
    scope: String,
    name: String,
}

fn npm_part(part: &str) -> bool {
    !part.is_empty()
        && !part.starts_with('.')
        && !part.starts_with('_')
        && part.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_')
        })
}

impl NpmName {
    /// Parse `@scope/name` with npm's rules for new packages: lowercase, URL-safe
    /// characters only (`a-z 0-9 - . _`), neither part starting with `.` or `_`, at most
    /// 214 characters. Unscoped names are refused.
    pub fn parse(full: &str) -> Option<Self> {
        if full.len() > NPM_MAX_NAME {
            return None;
        }
        let (scope, name) = full.strip_prefix('@')?.split_once('/')?;
        (npm_part(scope) && npm_part(name)).then(|| Self {
            scope: scope.to_owned(),
            name: name.to_owned(),
        })
    }

    /// The scope without `@`.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// The name without the scope.
    pub fn unscoped(&self) -> &str {
        &self.name
    }

    /// `@scope/name`.
    pub fn full(&self) -> String {
        format!("@{}/{}", self.scope, self.name)
    }

    /// The tarball file name of a version: `name-<version>.tgz` (npm's convention).
    pub fn tarball(&self, version: &str) -> String {
        format!("{}-{version}.tgz", self.name)
    }
}

/// An npm version: strict SemVer 2.0 (npm refuses anything else).
pub fn npm_version(text: &str) -> Option<semver::Version> {
    if text.len() > MAX_FIELD || text.starts_with('v') || text.starts_with('=') {
        return None;
    }
    semver::Version::parse(text).ok()
}

/// A dist-tag: 1–64 characters of `A-Z a-z 0-9 - . _`, and not something npm would read
/// as a version or range (npm refuses such tags).
pub fn npm_tag(tag: &str) -> bool {
    let version_like =
        |t: &str| semver::Version::parse(t).is_ok() || semver::VersionReq::parse(t).is_ok();
    (1..=64).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        && !version_like(tag)
        && !(tag.starts_with('v') && version_like(&tag[1..]))
}

/// Windows device names cargo refuses as crate names.
const RESERVED_CRATE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A crate name as cargo and crates.io accept it: 1–64 ASCII characters, a letter first,
/// then letters, digits, `-` or `_`, and not a Windows device name.
pub fn crate_name(name: &str) -> bool {
    (1..=CRATE_MAX_NAME).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !RESERVED_CRATE_NAMES.contains(&name.to_ascii_lowercase().as_str())
}

/// The name two crates collide on (crates.io: case-insensitive, `-` equals `_`).
pub fn crate_key(name: &str) -> String {
    name.to_ascii_lowercase().replace('-', "_")
}

/// A crate version: SemVer 2.0, at most 255 bytes.
pub fn crate_version(text: &str) -> Option<semver::Version> {
    if text.len() > MAX_FIELD {
        return None;
    }
    semver::Version::parse(text).ok()
}

/// The version two crate versions collide on: build metadata does not count (crates.io).
pub fn crate_version_key(version: &semver::Version) -> String {
    let mut v = version.clone();
    v.build = semver::BuildMetadata::EMPTY;
    v.to_string()
}

/// The sparse index file of a crate (cargo's layout): `1/a`, `2/ab`, `3/a/abc`,
/// `ab/cd/abcd...`, always lowercase.
pub fn index_path(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.len() {
        1 => format!("1/{lower}"),
        2 => format!("2/{lower}"),
        3 => format!("3/{}/{lower}", &lower[..1]),
        _ => format!("{}/{}/{lower}", &lower[..2], &lower[2..4]),
    }
}

/// Recognise an index file path (the segments after `index/`) and return the crate name
/// it names, if the directories match the name as cargo lays them out.
pub fn index_lookup(segments: &[&str]) -> Option<String> {
    let name = *segments.last()?;
    if !crate_name(name) || name.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    (index_path(name) == segments.join("/")).then(|| name.to_owned())
}

fn generic_text(text: &str, extra: &[u8]) -> bool {
    (1..=MAX_FIELD).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && !text.ends_with('.')
        && !text.contains("..")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b) || extra.contains(&b))
}

/// A generic package name: `A-Z a-z 0-9 . _ -`, starting with a letter or digit, no `..`
/// and no trailing `.`, at most 255 characters.
pub fn generic_name(name: &str) -> bool {
    generic_text(name, b"")
}

/// A generic package version: like a name plus `+`; `latest` is reserved for downloads.
pub fn generic_version(version: &str) -> bool {
    generic_text(version, b"+") && version != "latest"
}

/// A generic file name: like a name plus `+ ~ @`.
pub fn generic_file(file: &str) -> bool {
    generic_text(file, b"+~@")
}

/// Decode one percent-encoded path segment strictly: `%XX` escapes must be complete and
/// the result valid UTF-8 without control characters. `+` stays `+` (paths, not forms).
pub fn decode_segment(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_names() {
        let n = NpmName::parse("@team/left-pad.js").unwrap();
        assert_eq!((n.scope(), n.unscoped()), ("team", "left-pad.js"));
        assert_eq!(n.full(), "@team/left-pad.js");
        assert_eq!(n.tarball("1.0.0"), "left-pad.js-1.0.0.tgz");
        for bad in [
            "left-pad",
            "@team",
            "@team/",
            "@/x",
            "@Team/x",
            "@team/X",
            "@team/.x",
            "@team/_x",
            "@.team/x",
            "@team/a/b",
            "@team/a b",
            "@team/a%2fb",
            "@team/../x",
            "@team/~x",
            "@team/x!",
        ] {
            assert!(NpmName::parse(bad).is_none(), "{bad}");
        }
        assert!(NpmName::parse(&format!("@t/{}", "a".repeat(211))).is_some());
        assert!(NpmName::parse(&format!("@t/{}", "a".repeat(212))).is_none());
    }

    #[test]
    fn npm_versions_and_tags() {
        assert!(npm_version("1.2.3-beta.1+build").is_some());
        for bad in ["1.2", "v1.2.3", "=1.2.3", "01.2.3", "latest", ""] {
            assert!(npm_version(bad).is_none(), "{bad}");
        }
        for good in ["latest", "beta", "next-2", "rc.1"] {
            assert!(npm_tag(good), "{good}");
        }
        for bad in [
            "",
            "1.2.3",
            "v1.2.3",
            "1",
            "1.2",
            "a/b",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(!npm_tag(bad), "{bad}");
        }
    }

    #[test]
    fn crate_names_and_index() {
        for good in ["a", "serde", "serde_json", "tokio-util", "A1"] {
            assert!(crate_name(good), "{good}");
        }
        for bad in [
            "",
            "1abc",
            "-a",
            "a.b",
            "a b",
            "con",
            "NUL",
            "lpt9",
            &"a".repeat(65),
        ] {
            assert!(!crate_name(bad), "{bad}");
        }
        assert_eq!(crate_key("Serde-JSON"), "serde_json");
        assert_eq!(index_path("a"), "1/a");
        assert_eq!(index_path("ab"), "2/ab");
        assert_eq!(index_path("abc"), "3/a/abc");
        assert_eq!(index_path("Serde"), "se/rd/serde");
        assert_eq!(
            index_lookup(&["se", "rd", "serde"]).as_deref(),
            Some("serde")
        );
        assert_eq!(index_lookup(&["3", "a", "abc"]).as_deref(), Some("abc"));
        assert_eq!(index_lookup(&["1", "a"]).as_deref(), Some("a"));
        for bad in [
            &["se", "rd", "Serde"][..],
            &["xx", "rd", "serde"],
            &["3", "b", "abc"],
            &["config.json"],
            &["..", "..", "serde"],
            &["2", "a"],
        ] {
            assert!(index_lookup(bad).is_none(), "{bad:?}");
        }
        let v = crate_version("1.0.0+build.5").unwrap();
        assert_eq!(crate_version_key(&v), "1.0.0");
        assert!(crate_version("1.0").is_none());
    }

    #[test]
    fn generic_rules() {
        assert!(generic_name("my-app_v2.linux"));
        assert!(generic_version("1.2.3+build"));
        assert!(generic_file("app-1.0~rc@x86_64.tar.gz"));
        for bad in [
            "",
            ".hidden",
            "a..b",
            "a/b",
            "a\\b",
            "trailing.",
            "a b",
            "%2e",
        ] {
            assert!(!generic_name(bad), "{bad}");
            assert!(!generic_file(bad), "{bad}");
        }
        assert!(!generic_version("latest"));
        assert!(!generic_name(&"a".repeat(256)));
    }

    #[test]
    fn segments() {
        assert_eq!(decode_segment("%40team%2Fx").as_deref(), Some("@team/x"));
        assert_eq!(decode_segment("a+b").as_deref(), Some("a+b"));
        for bad in ["%", "%2", "%zz", "%00", "%0a", "%ff"] {
            assert!(decode_segment(bad).is_none(), "{bad}");
        }
    }
}
