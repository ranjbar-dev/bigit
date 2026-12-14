//! Cargo alternative registries: the publish body (`PUT /api/v1/crates/new`), sparse index
//! lines (RFC 2789), `config.json`, crate manifests and the JSON error body cargo shows.
//!
//! The publish body is `u32 LE` metadata length, the metadata JSON, `u32 LE` crate
//! length, the `.crate` bytes. The server reads the two lengths itself and streams the
//! crate into storage; this module validates the metadata and turns it into the index
//! line.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::names::{crate_key, crate_name, crate_version};

/// Largest metadata JSON of a publish (it carries the README).
pub const MAX_METADATA: u32 = 8 * 1024 * 1024;
/// Largest README kept.
pub const MAX_README: usize = 512 * 1024;

/// Why a publish was refused; shown by cargo.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{0}")]
pub struct CargoError(pub String);

fn bad(message: impl Into<String>) -> CargoError {
    CargoError(message.into())
}

/// The JSON error body cargo displays: `{"errors":[{"detail":"..."}]}`.
pub fn error_body(detail: &str) -> Value {
    json!({"errors": [{"detail": detail}]})
}

/// `config.json` of a sparse index.
pub fn config(dl: &str, api: &str) -> Value {
    json!({"dl": dl, "api": api, "auth-required": true})
}

#[derive(Debug, Clone, Deserialize)]
pub struct PublishDep {
    pub name: String,
    pub version_req: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default = "yes")]
    pub default_features: bool,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default = "normal")]
    pub kind: String,
    #[serde(default)]
    pub registry: Option<String>,
    #[serde(default)]
    pub explicit_name_in_toml: Option<String>,
}

fn yes() -> bool {
    true
}

fn normal() -> String {
    "normal".into()
}

/// The metadata JSON of `cargo publish` (fields BiGit uses; others are ignored).
#[derive(Debug, Clone, Deserialize)]
pub struct PublishMetadata {
    pub name: String,
    pub vers: String,
    #[serde(default)]
    pub deps: Vec<PublishDep>,
    #[serde(default)]
    pub features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub documentation: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub links: Option<String>,
    #[serde(default)]
    pub rust_version: Option<String>,
}

/// One dependency of an index line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexDep {
    pub name: String,
    pub req: String,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
    pub target: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub registry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub package: Option<String>,
}

/// An index line (one version of a crate).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexLine {
    pub name: String,
    pub vers: String,
    pub deps: Vec<IndexDep>,
    pub cksum: String,
    pub features: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub features2: BTreeMap<String, Vec<String>>,
    pub yanked: bool,
    pub links: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_version: Option<String>,
    pub v: u32,
}

/// A validated publish: the index line (without checksum and yank state yet) and the
/// descriptive fields the UI shows.
#[derive(Debug, Clone)]
pub struct ValidCrate {
    pub name: String,
    pub vers: String,
    pub version: semver::Version,
    pub line: IndexLine,
    pub readme: Option<String>,
    /// `{description, license, homepage, repository, documentation, keywords, categories,
    /// authors}` for the package page.
    pub info: Value,
}

fn short(text: &str, max: usize) -> bool {
    text.len() <= max
        && !text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

fn feature_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.'))
}

fn feature_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.' | b'/' | b':' | b'?')
        })
}

fn optional_text(value: &Option<String>, max: usize, what: &str) -> Result<(), CargoError> {
    match value {
        Some(v) if !short(v, max) => Err(bad(format!(
            "the {what} is too long or contains control characters"
        ))),
        _ => Ok(()),
    }
}

/// Validate the metadata of a publish and build its index line.
pub fn validate(meta: PublishMetadata) -> Result<ValidCrate, CargoError> {
    if !crate_name(&meta.name) {
        return Err(bad(format!(
            "invalid crate name {:?}: use 1-64 ASCII letters, digits, '-' or '_', starting with a letter",
            meta.name
        )));
    }
    let version = crate_version(&meta.vers).ok_or_else(|| {
        bad(format!(
            "invalid version {:?}: cargo needs SemVer",
            meta.vers
        ))
    })?;
    if meta.deps.len() > 500 || meta.features.len() > 300 {
        return Err(bad("too many dependencies or features"));
    }
    let mut deps = Vec::with_capacity(meta.deps.len());
    for d in meta.deps {
        if !crate_name(&d.name) {
            return Err(bad(format!("invalid dependency name {:?}", d.name)));
        }
        if let Some(rename) = &d.explicit_name_in_toml
            && !crate_name(rename)
        {
            return Err(bad(format!("invalid dependency rename {rename:?}")));
        }
        if d.version_req.len() > 200 || semver::VersionReq::parse(&d.version_req).is_err() {
            return Err(bad(format!("invalid version requirement for {}", d.name)));
        }
        if !matches!(d.kind.as_str(), "normal" | "dev" | "build") {
            return Err(bad(format!("invalid dependency kind {:?}", d.kind)));
        }
        if d.features.len() > 300 || !d.features.iter().all(|f| feature_value(f)) {
            return Err(bad(format!("invalid features for dependency {}", d.name)));
        }
        if d.target
            .as_ref()
            .is_some_and(|t| t.is_empty() || !short(t, 500))
        {
            return Err(bad(format!("invalid target for dependency {}", d.name)));
        }
        if d.registry
            .as_ref()
            .is_some_and(|r| r.is_empty() || !short(r, 2048) || r.chars().any(char::is_whitespace))
        {
            return Err(bad(format!("invalid registry for dependency {}", d.name)));
        }
        let (name, package) = match d.explicit_name_in_toml {
            Some(rename) => (rename, Some(d.name)),
            None => (d.name, None),
        };
        deps.push(IndexDep {
            name,
            req: d.version_req,
            features: d.features,
            optional: d.optional,
            default_features: d.default_features,
            target: d.target,
            kind: d.kind,
            registry: d.registry,
            package,
        });
    }
    let mut features = BTreeMap::new();
    let mut features2 = BTreeMap::new();
    for (name, values) in meta.features {
        if !feature_name(&name) || values.len() > 300 || !values.iter().all(|v| feature_value(v)) {
            return Err(bad(format!("invalid feature {name:?}")));
        }
        // Features using `dep:` or `?/` go to `features2` (index format v2), so older
        // cargo versions skip them instead of failing.
        if values
            .iter()
            .any(|v| v.starts_with("dep:") || v.contains("?/"))
        {
            features2.insert(name, values);
        } else {
            features.insert(name, values);
        }
    }
    if meta
        .links
        .as_ref()
        .is_some_and(|l| l.is_empty() || !short(l, 200))
    {
        return Err(bad("invalid links value"));
    }
    if let Some(rv) = &meta.rust_version
        && (rv.len() > 50 || semver::VersionReq::parse(rv).is_err())
    {
        return Err(bad("invalid rust-version"));
    }
    optional_text(&meta.description, 4096, "description")?;
    for (value, what) in [
        (&meta.documentation, "documentation URL"),
        (&meta.homepage, "homepage URL"),
        (&meta.repository, "repository URL"),
        (&meta.license, "license"),
    ] {
        optional_text(value, 2048, what)?;
    }
    let lists = [&meta.keywords, &meta.categories, &meta.authors];
    if lists
        .iter()
        .any(|l| l.len() > 50 || l.iter().any(|v| !short(v, 256)))
    {
        return Err(bad("too many or too long keywords, categories or authors"));
    }
    let v = if features2.is_empty() { 1 } else { 2 };
    let info = json!({
        "description": meta.description,
        "license": meta.license,
        "homepage": meta.homepage,
        "repository": meta.repository,
        "documentation": meta.documentation,
        "keywords": meta.keywords,
        "categories": meta.categories,
        "authors": meta.authors,
    });
    Ok(ValidCrate {
        line: IndexLine {
            name: meta.name.clone(),
            vers: meta.vers.clone(),
            deps,
            cksum: String::new(),
            features,
            features2,
            yanked: false,
            links: meta.links,
            rust_version: meta.rust_version,
            v,
        },
        readme: meta
            .readme
            .filter(|r| !r.is_empty())
            .map(|r| super::npm::clip(r, MAX_README)),
        name: meta.name,
        vers: meta.vers,
        version,
        info,
    })
}

/// Parse the metadata JSON of a publish.
pub fn parse_metadata(json: &[u8]) -> Result<ValidCrate, CargoError> {
    let meta: PublishMetadata =
        serde_json::from_slice(json).map_err(|e| bad(format!("invalid publish metadata: {e}")))?;
    validate(meta)
}

/// What the packaged `Cargo.toml` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `package.metadata.bigit.project`: where to publish inside the group.
    pub project: Option<String>,
}

/// Check that the packaged `Cargo.toml` names the published crate and version.
pub fn check_manifest(bytes: &[u8], name: &str, vers: &str) -> Result<Manifest, CargoError> {
    let text = std::str::from_utf8(bytes).map_err(|_| bad("Cargo.toml is not UTF-8"))?;
    let doc: toml::Table = text
        .parse()
        .map_err(|_| bad("the packaged Cargo.toml cannot be parsed"))?;
    let package = doc
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| bad("the packaged Cargo.toml has no [package] section"))?;
    if package.get("name").and_then(toml::Value::as_str) != Some(name)
        || package.get("version").and_then(toml::Value::as_str) != Some(vers)
    {
        return Err(bad(
            "the packaged Cargo.toml does not match the published name and version",
        ));
    }
    let project = match package
        .get("metadata")
        .and_then(|m| m.get("bigit"))
        .and_then(|b| b.get("project"))
    {
        None => None,
        Some(toml::Value::String(p)) if !p.is_empty() && p.len() <= 703 => Some(p.clone()),
        Some(_) => return Err(bad("package.metadata.bigit.project must be a project path")),
    };
    Ok(Manifest { project })
}

/// The JSON of `GET /api/v1/crates?q=` (cargo search).
pub fn search_body(hits: &[(String, String, Option<String>)], total: usize) -> Value {
    let crates: Vec<Value> = hits
        .iter()
        .map(|(name, max_version, description)| {
            json!({"name": name, "max_version": max_version, "description": description})
        })
        .collect();
    json!({"crates": crates, "meta": {"total": total}})
}

/// The key two crates collide on (see [`crate_key`]).
pub fn key(name: &str) -> String {
    crate_key(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> Value {
        json!({
            "name": "demo-crate", "vers": "0.1.0+build",
            "deps": [
                {"name": "serde", "version_req": "^1", "features": ["derive"], "optional": true,
                 "default_features": false, "target": null, "kind": "normal",
                 "registry": "https://github.com/rust-lang/crates.io-index"},
                {"name": "inner", "version_req": "=0.2", "features": [], "optional": false,
                 "default_features": true, "target": "cfg(unix)", "kind": "dev",
                 "explicit_name_in_toml": "renamed"}
            ],
            "features": {"default": ["std"], "std": [], "json": ["dep:serde", "serde?/std"]},
            "authors": ["A"], "description": "Demo", "readme": "# Demo", "keywords": ["x"],
            "categories": [], "license": "MIT", "links": null, "rust_version": "1.80",
            "badges": {}, "readme_file": "README.md", "repository": null
        })
    }

    #[test]
    fn builds_index_line() {
        let c = parse_metadata(&serde_json::to_vec(&meta()).unwrap()).unwrap();
        assert_eq!(c.readme.as_deref(), Some("# Demo"));
        let line = serde_json::to_value(&c.line).unwrap();
        assert_eq!(line["name"], "demo-crate");
        assert_eq!(line["vers"], "0.1.0+build");
        assert_eq!(line["v"], 2);
        assert_eq!(line["features"], json!({"default": ["std"], "std": []}));
        assert_eq!(
            line["features2"],
            json!({"json": ["dep:serde", "serde?/std"]})
        );
        assert_eq!(line["rust_version"], "1.80");
        assert_eq!(line["links"], Value::Null);
        assert_eq!(
            line["deps"][0]["registry"],
            "https://github.com/rust-lang/crates.io-index"
        );
        assert!(line["deps"][0].get("package").is_none());
        assert_eq!(line["deps"][1]["name"], "renamed");
        assert_eq!(line["deps"][1]["package"], "inner");
        assert_eq!(line["deps"][1]["req"], "=0.2");
        assert!(line["deps"][1].get("registry").is_none());
        assert_eq!(c.info["license"], "MIT");
    }

    #[test]
    fn refuses_bad_metadata() {
        let edits: [(&str, Value); 11] = [
            ("/name", json!("1bad")),
            ("/name", json!("nul")),
            ("/vers", json!("1.0")),
            ("/deps/0/name", json!("bad name")),
            ("/deps/0/version_req", json!("not a req")),
            ("/deps/0/kind", json!("weird")),
            ("/deps/0/registry", json!("")),
            ("/deps/1/explicit_name_in_toml", json!("../x")),
            ("/features/bad name", json!([])),
            ("/rust_version", json!("latest")),
            ("/description", json!("a\u{0}b")),
        ];
        for (path, value) in edits {
            let mut m = meta();
            if let Some((parent, key)) = path.rsplit_once('/')
                && let Some(obj) = m.pointer_mut(parent).and_then(Value::as_object_mut)
            {
                obj.insert(key.to_owned(), value.clone());
            }
            assert!(
                parse_metadata(&serde_json::to_vec(&m).unwrap()).is_err(),
                "{path} = {value}"
            );
        }
        assert!(parse_metadata(b"{").is_err());
        assert!(parse_metadata(b"{\"name\":\"x\"}").is_err());
    }

    #[test]
    fn manifests() {
        let toml = b"[package]\nname = \"demo\"\nversion = \"1.0.0\"\n\n[package.metadata.bigit]\nproject = \"sub/app\"\n";
        assert_eq!(
            check_manifest(toml, "demo", "1.0.0")
                .unwrap()
                .project
                .as_deref(),
            Some("sub/app")
        );
        assert!(check_manifest(toml, "demo", "1.0.1").is_err());
        assert!(check_manifest(toml, "other", "1.0.0").is_err());
        assert!(
            check_manifest(
                b"[package]\nname = \"demo\"\nversion = \"1.0.0\"\n",
                "demo",
                "1.0.0"
            )
            .unwrap()
            .project
            .is_none()
        );
        assert!(check_manifest(b"not toml = = =", "demo", "1.0.0").is_err());
        assert!(check_manifest(b"[package]\nname = \"demo\"\nversion = \"1.0.0\"\nmetadata = {bigit = {project = 5}}\n", "demo", "1.0.0").is_err());
    }

    #[test]
    fn bodies() {
        assert_eq!(error_body("no")["errors"][0]["detail"], "no");
        assert_eq!(config("d", "a")["auth-required"], true);
        let s = search_body(&[("demo".into(), "1.0.0".into(), None)], 1);
        assert_eq!(s["crates"][0]["max_version"], "1.0.0");
        assert_eq!(s["meta"]["total"], 1);
    }
}
