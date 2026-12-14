//! The npm registry protocol: the `npm publish` body, packuments and dist-tags.
//!
//! `npm publish` sends one JSON document whose `_attachments.<file>.data` holds the
//! tarball in base64. [`Splitter`] reads that document as a stream: everything except the
//! attachment data is copied into a small, capped metadata buffer (with `"data": ""`),
//! and the attachment is base64-decoded on the fly into the caller's output buffer, so
//! the tarball is never held in memory, neither encoded nor decoded. The metadata is then
//! parsed with serde ([`parse_publish`]).
use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::names::{NpmName, npm_tag, npm_version};

/// Caps for one publish body.
#[derive(Debug, Clone, Copy)]
pub struct SplitLimits {
    /// The document without the attachment data.
    pub max_metadata: usize,
    /// Decoded attachment bytes.
    pub max_attachment: u64,
}

/// Why a publish body was refused. Messages are shown by the npm client.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NpmError {
    #[error("the publish document is not valid JSON")]
    Syntax,
    #[error("the publish document is too large")]
    MetadataTooLarge,
    #[error("the package tarball is larger than {0} bytes")]
    TarballTooLarge(u64),
    #[error("the attachment is not valid base64")]
    Base64,
    #[error("exactly one tarball attachment is allowed (provenance is not supported)")]
    Attachments,
    #[error("{0}")]
    Invalid(String),
}

fn invalid(message: impl Into<String>) -> NpmError {
    NpmError::Invalid(message.into())
}

/// Where an object sits in the publish document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Root,
    Attachments,
    Attachment,
    Other,
}

#[derive(Debug)]
enum Frame {
    Object {
        role: Role,
        expect_key: bool,
        key: Option<String>,
    },
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lex {
    /// Between tokens.
    Structure,
    /// Inside a string (`key`: an object key whose bytes are collected).
    Text { escape: bool, key: bool },
    /// Inside the attachment's `data` string.
    Data { escape: bool },
    /// After the root object closed.
    Done,
}

/// Information about the attachment once the body is complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentInfo {
    /// The `_attachments` key (npm: `@scope/name-1.0.0.tgz`).
    pub name: String,
    /// Decoded bytes.
    pub size: u64,
}

/// The publish body with the attachment data taken out.
#[derive(Debug)]
pub struct Split {
    /// The JSON document with `"data": ""`.
    pub metadata: Vec<u8>,
    pub attachment: Option<AttachmentInfo>,
}

/// Streaming splitter for `npm publish` bodies (see the module documentation).
#[derive(Debug)]
pub struct Splitter {
    limits: SplitLimits,
    metadata: Vec<u8>,
    stack: Vec<Frame>,
    lex: Lex,
    key: Vec<u8>,
    key_overflow: bool,
    quad: [u8; 4],
    quad_len: usize,
    padded: bool,
    attachment: Option<AttachmentInfo>,
    data_done: bool,
    started: bool,
}

const MAX_DEPTH: usize = 64;
const MAX_KEY: usize = 4096;

fn b64(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

impl Splitter {
    pub fn new(limits: SplitLimits) -> Self {
        Self {
            limits,
            metadata: Vec::with_capacity(16 * 1024),
            stack: Vec::new(),
            lex: Lex::Structure,
            key: Vec::new(),
            key_overflow: false,
            quad: [0; 4],
            quad_len: 0,
            padded: false,
            attachment: None,
            data_done: false,
            started: false,
        }
    }

    /// Whether the attachment data has been read completely (the rest of the body is
    /// metadata only).
    pub fn attachment_done(&self) -> bool {
        self.data_done
    }

    fn emit(&mut self, b: u8) -> Result<(), NpmError> {
        if self.metadata.len() >= self.limits.max_metadata {
            return Err(NpmError::MetadataTooLarge);
        }
        self.metadata.push(b);
        Ok(())
    }

    fn quad(&mut self, out: &mut Vec<u8>) -> Result<(), NpmError> {
        let q = self.quad;
        let v = |i: usize| b64(q[i]).ok_or(NpmError::Base64);
        let (a, b) = (v(0)?, v(1)?);
        let mut bytes = [a << 2 | b >> 4, 0, 0];
        let mut n = 1;
        if q[2] == b'=' {
            if q[3] != b'=' {
                return Err(NpmError::Base64);
            }
            self.padded = true;
        } else {
            let c = v(2)?;
            bytes[1] = (b << 4) | (c >> 2);
            n = 2;
            if q[3] == b'=' {
                self.padded = true;
            } else {
                bytes[2] = (c << 6) | v(3)?;
                n = 3;
            }
        }
        let info = self.attachment.as_mut().ok_or(NpmError::Syntax)?;
        info.size += n as u64;
        if info.size > self.limits.max_attachment {
            return Err(NpmError::TarballTooLarge(self.limits.max_attachment));
        }
        out.extend_from_slice(&bytes[..n]);
        self.quad_len = 0;
        Ok(())
    }

    fn data_byte(&mut self, c: u8, out: &mut Vec<u8>) -> Result<(), NpmError> {
        if self.padded || !(b64(c).is_some() || c == b'=') {
            return Err(NpmError::Base64);
        }
        self.quad[self.quad_len] = c;
        self.quad_len += 1;
        if self.quad_len == 4 {
            self.quad(out)?;
        }
        Ok(())
    }

    /// A value starts in the current frame: is it the attachment's `data` string?
    fn value_role(&self) -> Role {
        match self.stack.last() {
            Some(Frame::Object { role, key, .. }) => match (role, key.as_deref()) {
                (Role::Root, Some("_attachments")) => Role::Attachments,
                (Role::Attachments, Some(_)) => Role::Attachment,
                _ => Role::Other,
            },
            _ => Role::Other,
        }
    }

    fn in_data_position(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(Frame::Object { role: Role::Attachment, key: Some(k), expect_key: false }) if k == "data"
        )
    }

    fn end_key(&mut self) -> Result<(), NpmError> {
        let key = if self.key_overflow {
            None
        } else {
            let mut quoted = Vec::with_capacity(self.key.len() + 2);
            quoted.push(b'"');
            quoted.extend_from_slice(&self.key);
            quoted.push(b'"');
            Some(serde_json::from_slice::<String>(&quoted).map_err(|_| NpmError::Syntax)?)
        };
        self.key.clear();
        self.key_overflow = false;
        match self.stack.last_mut() {
            Some(Frame::Object {
                key: slot,
                expect_key,
                ..
            }) => {
                *slot = key;
                *expect_key = false;
                Ok(())
            }
            _ => Err(NpmError::Syntax),
        }
    }

    /// Feed the next chunk of the body. Decoded attachment bytes are appended to `out`.
    pub fn push(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<(), NpmError> {
        for &c in chunk {
            match self.lex {
                Lex::Data { escape } => {
                    if escape {
                        // Only `\/` can appear in base64 text.
                        if c != b'/' {
                            return Err(NpmError::Base64);
                        }
                        self.lex = Lex::Data { escape: false };
                        self.data_byte(b'/', out)?;
                    } else if c == b'\\' {
                        self.lex = Lex::Data { escape: true };
                    } else if c == b'"' {
                        if self.quad_len != 0 {
                            return Err(NpmError::Base64);
                        }
                        self.emit(b'"')?;
                        self.data_done = true;
                        self.lex = Lex::Structure;
                    } else {
                        self.data_byte(c, out)?;
                    }
                }
                Lex::Text { escape, key } => {
                    self.emit(c)?;
                    if c < 0x20 {
                        return Err(NpmError::Syntax);
                    }
                    let mut collect = key;
                    if escape {
                        self.lex = Lex::Text { escape: false, key };
                    } else if c == b'\\' {
                        self.lex = Lex::Text { escape: true, key };
                    } else if c == b'"' {
                        self.lex = Lex::Structure;
                        collect = false;
                        if key {
                            self.end_key()?;
                        }
                    }
                    if collect {
                        if self.key.len() < MAX_KEY {
                            self.key.push(c);
                        } else {
                            self.key_overflow = true;
                        }
                    }
                }
                Lex::Done => {
                    if !c.is_ascii_whitespace() {
                        return Err(NpmError::Syntax);
                    }
                }
                Lex::Structure => self.structure(c)?,
            }
        }
        Ok(())
    }

    fn structure(&mut self, c: u8) -> Result<(), NpmError> {
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => return self.emit(c),
            _ => {}
        }
        if !self.started {
            if c != b'{' {
                return Err(NpmError::Syntax);
            }
            self.started = true;
            self.stack.push(Frame::Object {
                role: Role::Root,
                expect_key: true,
                key: None,
            });
            return self.emit(c);
        }
        let expect_key = matches!(
            self.stack.last(),
            Some(Frame::Object {
                expect_key: true,
                ..
            })
        );
        match c {
            b'"' if expect_key => {
                self.emit(c)?;
                self.lex = Lex::Text {
                    escape: false,
                    key: true,
                };
            }
            b'"' if self.in_data_position() => {
                if self.data_done || self.attachment.is_none() {
                    return Err(NpmError::Attachments);
                }
                self.emit(c)?;
                self.lex = Lex::Data { escape: false };
            }
            b'"' => {
                self.emit(c)?;
                self.lex = Lex::Text {
                    escape: false,
                    key: false,
                };
            }
            b'{' | b'[' => {
                if self.stack.len() >= MAX_DEPTH {
                    return Err(NpmError::Syntax);
                }
                let role = self.value_role();
                if role == Role::Attachment {
                    if self.attachment.is_some() {
                        return Err(NpmError::Attachments);
                    }
                    let name = match self.stack.last() {
                        Some(Frame::Object { key: Some(k), .. }) => k.clone(),
                        _ => return Err(NpmError::Attachments),
                    };
                    self.attachment = Some(AttachmentInfo { name, size: 0 });
                }
                self.stack.push(if c == b'{' {
                    Frame::Object {
                        role,
                        expect_key: true,
                        key: None,
                    }
                } else {
                    Frame::Array
                });
                self.emit(c)?;
            }
            b'}' | b']' => {
                match (self.stack.pop(), c) {
                    (Some(Frame::Object { .. }), b'}') | (Some(Frame::Array), b']') => {}
                    _ => return Err(NpmError::Syntax),
                }
                self.emit(c)?;
                if self.stack.is_empty() {
                    self.lex = Lex::Done;
                }
            }
            b',' => {
                if let Some(Frame::Object {
                    expect_key, key, ..
                }) = self.stack.last_mut()
                {
                    *expect_key = true;
                    *key = None;
                }
                self.emit(c)?;
            }
            b':' => self.emit(c)?,
            // Numbers, true, false, null: copied, validated by serde later.
            b'-' | b'+' | b'.' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => self.emit(c)?,
            _ => return Err(NpmError::Syntax),
        }
        Ok(())
    }

    /// The body ended: the document must be complete.
    pub fn finish(self) -> Result<Split, NpmError> {
        if self.lex != Lex::Done {
            return Err(NpmError::Syntax);
        }
        if self.attachment.is_some() && !self.data_done {
            return Err(NpmError::Attachments);
        }
        Ok(Split {
            metadata: self.metadata,
            attachment: self.attachment,
        })
    }
}

// ---------------------------------------------------------------------------------------
// The publish document.

#[derive(Deserialize)]
struct Document {
    name: String,
    #[serde(rename = "dist-tags", default)]
    dist_tags: BTreeMap<String, String>,
    #[serde(default)]
    versions: Map<String, Value>,
    #[serde(rename = "_attachments", default)]
    attachments: Map<String, Value>,
    #[serde(default)]
    readme: Option<String>,
}

/// A new version to store.
#[derive(Debug, Clone)]
pub struct NewVersion {
    pub version: String,
    /// The version manifest without `dist`, `readme` and `readmeFilename`.
    pub manifest: Map<String, Value>,
    /// Dist-tags to point at this version.
    pub tags: Vec<String>,
    /// `dist.integrity` and `dist.shasum` as sent, verified against the bytes.
    pub integrity: Option<String>,
    pub shasum: Option<String>,
    /// `length` of the attachment as declared.
    pub declared_length: Option<u64>,
    pub readme: Option<String>,
}

/// A document without a tarball: `npm deprecate` and the first step of a single-version
/// `npm unpublish` send the packument back with changes.
#[derive(Debug, Clone, Default)]
pub struct Update {
    /// Every version listed, with its `deprecated` message (`None`/empty: not deprecated).
    pub versions: BTreeMap<String, Option<String>>,
    /// The dist-tags sent.
    pub tags: BTreeMap<String, String>,
}

/// What a `PUT /<package>` asks for.
#[derive(Debug, Clone)]
pub enum Publish {
    New(NewVersion),
    Update(Update),
}

/// Largest stored version manifest.
pub const MAX_MANIFEST: usize = 256 * 1024;
/// Largest README kept.
pub const MAX_README: usize = 512 * 1024;

/// Cut `text` to at most `max` bytes on a character boundary.
pub fn clip(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Parse and validate a publish document for the package `name` (from the URL).
pub fn parse_publish(
    metadata: &[u8],
    name: &NpmName,
    attachment: Option<&AttachmentInfo>,
) -> Result<Publish, NpmError> {
    let doc: Document = serde_json::from_slice(metadata).map_err(|_| NpmError::Syntax)?;
    let full = name.full();
    if doc.name != full {
        return Err(invalid("the package name does not match the URL"));
    }
    for (tag, version) in &doc.dist_tags {
        if !npm_tag(tag) || npm_version(version).is_none() {
            return Err(invalid(format!("invalid dist-tag {tag:?}")));
        }
    }
    let Some(attachment) = attachment else {
        let mut update = Update {
            tags: doc.dist_tags,
            ..Update::default()
        };
        if !doc.attachments.is_empty() {
            return Err(NpmError::Attachments);
        }
        for (version, manifest) in &doc.versions {
            if npm_version(version).is_none() {
                return Err(invalid(format!("invalid version {version:?}")));
            }
            let deprecated = match manifest.get("deprecated") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s.is_empty() => None,
                Some(Value::String(s)) if s.len() <= 1024 => Some(s.clone()),
                _ => return Err(invalid("invalid deprecation message")),
            };
            update.versions.insert(version.clone(), deprecated);
        }
        return Ok(Publish::Update(update));
    };
    if doc.versions.len() != 1 || doc.attachments.len() != 1 {
        return Err(invalid(
            "a publish must contain exactly one version and one tarball",
        ));
    }
    let (version, manifest) = doc.versions.into_iter().next().ok_or(NpmError::Syntax)?;
    if npm_version(&version).is_none() {
        return Err(invalid(format!(
            "invalid version {version:?}: npm needs SemVer"
        )));
    }
    if attachment.name != format!("{full}-{version}.tgz") {
        return Err(invalid(
            "the tarball attachment name does not match the version",
        ));
    }
    let Value::Object(mut manifest) = manifest else {
        return Err(NpmError::Syntax);
    };
    if manifest.get("name").and_then(Value::as_str) != Some(full.as_str())
        || manifest.get("version").and_then(Value::as_str) != Some(version.as_str())
    {
        return Err(invalid("the version manifest does not match the package"));
    }
    let declared_length = doc
        .attachments
        .values()
        .next()
        .and_then(|a| a.get("length"))
        .and_then(Value::as_u64);
    let dist = manifest.remove("dist");
    let text = |key: &str| {
        dist.as_ref()
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let readme = match manifest.remove("readme") {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        _ => doc.readme.filter(|s| !s.is_empty()),
    }
    .map(|s| clip(s, MAX_README));
    manifest.remove("readmeFilename");
    manifest.remove("deprecated");
    manifest.insert("_id".into(), Value::String(format!("{full}@{version}")));
    if serde_json::to_vec(&manifest).map_or(true, |v| v.len() > MAX_MANIFEST) {
        return Err(invalid("the version manifest is too large"));
    }
    let tags = doc
        .dist_tags
        .iter()
        .filter(|(_, v)| **v == version)
        .map(|(t, _)| t.clone())
        .collect();
    Ok(Publish::New(NewVersion {
        integrity: text("integrity"),
        shasum: text("shasum"),
        version,
        manifest,
        tags,
        declared_length,
        readme,
    }))
}

/// Whether `integrity` (a Subresource Integrity string, as npm sends it) names the
/// content: every `sha512`/`sha1` hash it lists must match, and it must list one.
pub fn integrity_matches(integrity: &str, sha512: &[u8], sha1: &[u8]) -> bool {
    let mut known = 0;
    for token in integrity.split_ascii_whitespace() {
        let Some((alg, rest)) = token.split_once('-') else {
            return false;
        };
        let digest = rest.split('?').next().unwrap_or_default();
        let expected: &[u8] = match alg {
            "sha512" => sha512,
            "sha1" => sha1,
            _ => continue,
        };
        match STANDARD.decode(digest) {
            Ok(bytes) if bytes == expected => known += 1,
            _ => return false,
        }
    }
    known > 0
}

/// The SRI form of a SHA-512 digest.
pub fn integrity(sha512: &[u8]) -> String {
    format!("sha512-{}", STANDARD.encode(sha512))
}

/// Whether `body` (a dist-tag PUT body) is a JSON string naming a valid version.
pub fn tag_body(body: &[u8]) -> Option<String> {
    let version: String = serde_json::from_slice(body).ok()?;
    npm_version(&version).map(|_| version)
}

// ---------------------------------------------------------------------------------------
// Packuments.

/// One stored version, as the packument needs it.
#[derive(Debug, Clone)]
pub struct VersionEntry {
    pub version: String,
    pub manifest: Value,
    pub deprecated: Option<String>,
    pub tarball: String,
    pub shasum: Option<String>,
    pub integrity: Option<String>,
    pub created: String,
}

/// `latest` when no tag names one: the highest release version, else the highest.
pub fn default_latest(entries: &[VersionEntry]) -> Option<String> {
    let parsed = entries
        .iter()
        .filter_map(|e| semver::Version::parse(&e.version).ok());
    let releases = parsed.clone().filter(|v| v.pre.is_empty()).max();
    releases.or_else(|| parsed.max()).map(|v| v.to_string())
}

fn dist(e: &VersionEntry) -> Value {
    let mut d = Map::new();
    d.insert("tarball".into(), Value::String(e.tarball.clone()));
    if let Some(s) = &e.shasum {
        d.insert("shasum".into(), Value::String(s.clone()));
    }
    if let Some(i) = &e.integrity {
        d.insert("integrity".into(), Value::String(i.clone()));
    }
    Value::Object(d)
}

fn tags_with_latest(entries: &[VersionEntry], tags: &BTreeMap<String, String>) -> Value {
    let mut tags = tags.clone();
    if !tags.contains_key("latest")
        && let Some(latest) = default_latest(entries)
    {
        tags.insert("latest".into(), latest);
    }
    json!(tags)
}

/// The full packument (`GET /<package>`).
pub fn packument(
    name: &str,
    entries: &[VersionEntry],
    tags: &BTreeMap<String, String>,
    modified: &str,
    readme: Option<&str>,
    rev: &str,
) -> Value {
    let mut versions = Map::new();
    let mut time = Map::new();
    for e in entries {
        let mut m = e.manifest.as_object().cloned().unwrap_or_default();
        m.insert("dist".into(), dist(e));
        if let Some(d) = &e.deprecated {
            m.insert("deprecated".into(), Value::String(d.clone()));
        }
        versions.insert(e.version.clone(), Value::Object(m));
        time.insert(e.version.clone(), Value::String(e.created.clone()));
    }
    if let Some(first) = entries.iter().map(|e| e.created.as_str()).min() {
        time.insert("created".into(), Value::String(first.to_owned()));
    }
    time.insert("modified".into(), Value::String(modified.to_owned()));
    let mut out = json!({
        "_id": name,
        "_rev": rev,
        "name": name,
        "dist-tags": tags_with_latest(entries, tags),
        "versions": versions,
        "time": time,
    });
    if let Some(r) = readme {
        out["readme"] = Value::String(r.to_owned());
    }
    out
}

/// Fields of a version kept in the abbreviated ("corgi") packument.
const ABBREVIATED: [&str; 16] = [
    "name",
    "version",
    "dependencies",
    "optionalDependencies",
    "devDependencies",
    "bundleDependencies",
    "bundledDependencies",
    "peerDependencies",
    "peerDependenciesMeta",
    "bin",
    "directories",
    "engines",
    "_hasShrinkwrap",
    "hasInstallScript",
    "cpu",
    "os",
];

/// The abbreviated packument (`Accept: application/vnd.npm.install-v1+json`).
pub fn abbreviated(
    name: &str,
    entries: &[VersionEntry],
    tags: &BTreeMap<String, String>,
    modified: &str,
) -> Value {
    let mut versions = Map::new();
    for e in entries {
        let mut m = Map::new();
        if let Some(full) = e.manifest.as_object() {
            for key in ABBREVIATED {
                if let Some(v) = full.get(key) {
                    m.insert(key.into(), v.clone());
                }
            }
        }
        m.insert("dist".into(), dist(e));
        if let Some(d) = &e.deprecated {
            m.insert("deprecated".into(), Value::String(d.clone()));
        }
        versions.insert(e.version.clone(), Value::Object(m));
    }
    json!({
        "name": name,
        "modified": modified,
        "dist-tags": tags_with_latest(entries, tags),
        "versions": versions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: SplitLimits = SplitLimits {
        max_metadata: 1 << 20,
        max_attachment: 1 << 20,
    };

    fn body(name: &str, version: &str, tarball: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "_id": name,
            "name": name,
            "description": "demo \"quoted\" \\ text",
            "dist-tags": {"latest": version},
            "versions": {version: {
                "name": name, "version": version, "readme": "# Hi",
                "dist": {"shasum": "x", "integrity": "y", "tarball": "http://x"},
            }},
            "access": null,
            "_attachments": {format!("{name}-{version}.tgz"): {
                "content_type": "application/octet-stream",
                "data": STANDARD.encode(tarball),
                "length": tarball.len(),
            }}
        }))
        .unwrap()
    }

    fn split(bytes: &[u8], chunk: usize) -> Result<(Split, Vec<u8>), NpmError> {
        let mut s = Splitter::new(LIMITS);
        let mut out = Vec::new();
        for c in bytes.chunks(chunk) {
            s.push(c, &mut out)?;
        }
        Ok((s.finish()?, out))
    }

    #[test]
    fn splits_in_any_chunking() {
        let tarball: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let raw = body("@team/demo", "1.0.0", &tarball);
        for chunk in [1, 2, 3, 7, 64, 1 << 20] {
            let (split, out) = split(&raw, chunk).unwrap();
            assert_eq!(out, tarball, "chunk {chunk}");
            let info = split.attachment.unwrap();
            assert_eq!(info.name, "@team/demo-1.0.0.tgz");
            assert_eq!(info.size, 1000);
            let meta: Value = serde_json::from_slice(&split.metadata).unwrap();
            assert_eq!(meta["_attachments"]["@team/demo-1.0.0.tgz"]["data"], "");
            assert_eq!(meta["description"], "demo \"quoted\" \\ text");
        }
        // Padding variants and the `\/` escape.
        for len in [0usize, 1, 2, 3] {
            let t = vec![0xfbu8; len];
            let raw = String::from_utf8(body("@team/demo", "1.0.0", &t))
                .unwrap()
                .replace('/', "\\/");
            let (_, out) = split(raw.as_bytes(), 5).unwrap();
            assert_eq!(out, t);
        }
    }

    #[test]
    fn refuses_bad_bodies() {
        let ok = body("@team/demo", "1.0.0", b"abc");
        let text = String::from_utf8(ok.clone()).unwrap();
        let data = STANDARD.encode(b"abc");
        for (bad, err) in [
            (text.replace(&data, "YW*j"), NpmError::Base64),
            (text.replace(&data, "YWJ"), NpmError::Base64),
            (text.replace(&data, "YQ==YQ=="), NpmError::Base64),
            (text[..text.len() - 1].to_owned(), NpmError::Syntax),
            (format!("{text}x"), NpmError::Syntax),
            (format!("[{text}]"), NpmError::Syntax),
        ] {
            assert_eq!(split(bad.as_bytes(), 3).unwrap_err(), err, "{bad}");
        }
        // Two attachments.
        let two = text.replace(
            "\"_attachments\":{",
            &format!("\"_attachments\":{{\"x.sigstore\":{{\"data\":\"{data}\"}},"),
        );
        assert_eq!(split(two.as_bytes(), 3).unwrap_err(), NpmError::Attachments);
        // Caps.
        let small = SplitLimits {
            max_metadata: 1 << 20,
            max_attachment: 2,
        };
        let mut s = Splitter::new(small);
        assert_eq!(
            s.push(&ok, &mut Vec::new()).unwrap_err(),
            NpmError::TarballTooLarge(2)
        );
        let mut s = Splitter::new(SplitLimits {
            max_metadata: 10,
            max_attachment: 1 << 20,
        });
        assert_eq!(
            s.push(&ok, &mut Vec::new()).unwrap_err(),
            NpmError::MetadataTooLarge
        );
        let deep = format!("{{\"a\":{}{}}}", "[".repeat(100), "]".repeat(100));
        assert_eq!(split(deep.as_bytes(), 9).unwrap_err(), NpmError::Syntax);
    }

    #[test]
    fn parses_publish() {
        let name = NpmName::parse("@team/demo").unwrap();
        let raw = body("@team/demo", "1.0.0", b"abc");
        let (s, _) = split(&raw, 16).unwrap();
        let Publish::New(v) = parse_publish(&s.metadata, &name, s.attachment.as_ref()).unwrap()
        else {
            panic!("expected a new version")
        };
        assert_eq!(v.version, "1.0.0");
        assert_eq!(v.tags, vec!["latest".to_owned()]);
        assert_eq!(v.readme.as_deref(), Some("# Hi"));
        assert_eq!(v.declared_length, Some(3));
        assert_eq!(
            (v.shasum.as_deref(), v.integrity.as_deref()),
            (Some("x"), Some("y"))
        );
        assert!(!v.manifest.contains_key("dist") && !v.manifest.contains_key("readme"));
        assert_eq!(v.manifest["_id"], "@team/demo@1.0.0");
        // Name mismatches.
        let other = NpmName::parse("@team/other").unwrap();
        assert!(parse_publish(&s.metadata, &other, s.attachment.as_ref()).is_err());
        let edits: [fn(&mut Value); 4] = [
            |d| d["versions"]["1.0.0"]["name"] = json!("@team/x"),
            |d| d["versions"]["1.0.0"]["version"] = json!("1.0.1"),
            |d| d["name"] = json!("@team/x"),
            |d| d["dist-tags"] = json!({"1.0": "1.0.0"}),
        ];
        for edit in edits {
            let mut doc: Value = serde_json::from_slice(&raw).unwrap();
            edit(&mut doc);
            let bad = serde_json::to_vec(&doc).unwrap();
            let (s, _) = split(&bad, 16).unwrap();
            assert!(
                parse_publish(&s.metadata, &name, s.attachment.as_ref()).is_err(),
                "{doc}"
            );
        }
        let mut doc: Value = serde_json::from_slice(&raw).unwrap();
        let versions = doc["versions"].take();
        doc["versions"] = json!({"1.0": versions["1.0.0"].clone()});
        let (s, _) = split(&serde_json::to_vec(&doc).unwrap(), 16).unwrap();
        assert!(parse_publish(&s.metadata, &name, s.attachment.as_ref()).is_err());
        // A deprecation update.
        let update = json!({"name": "@team/demo", "versions": {
            "1.0.0": {"deprecated": "use 2"}, "1.1.0": {"deprecated": ""}}, "dist-tags": {"latest": "1.1.0"}});
        let bytes = serde_json::to_vec(&update).unwrap();
        let Publish::Update(u) = parse_publish(&bytes, &name, None).unwrap() else {
            panic!("expected an update")
        };
        assert_eq!(u.versions["1.0.0"].as_deref(), Some("use 2"));
        assert_eq!(u.versions["1.1.0"], None);
        assert_eq!(u.tags["latest"], "1.1.0");
    }

    #[test]
    fn integrity_and_tags() {
        use sha1::Digest as _;
        let sha512 = sha2::Sha512::digest(b"abc");
        let sha1 = sha1::Sha1::digest(b"abc");
        let sri = integrity(&sha512);
        assert!(integrity_matches(&sri, &sha512, &sha1));
        assert!(integrity_matches(
            &format!("{sri} sha1-{}", STANDARD.encode(sha1)),
            &sha512,
            &sha1
        ));
        assert!(!integrity_matches("sha512-AAAA", &sha512, &sha1));
        assert!(!integrity_matches("md5-AAAA", &sha512, &sha1));
        assert!(!integrity_matches("", &sha512, &sha1));
        assert_eq!(tag_body(br#""1.2.3""#).as_deref(), Some("1.2.3"));
        assert!(tag_body(b"1.2.3").is_none());
        assert!(tag_body(br#""nope""#).is_none());
    }

    #[test]
    fn packuments() {
        let e = |v: &str, created: &str| VersionEntry {
            version: v.into(),
            manifest: json!({"name": "@t/d", "version": v, "dependencies": {"a": "^1"}, "scripts": {"x": "y"}}),
            deprecated: (v == "1.0.0").then(|| "old".into()),
            tarball: format!("https://h/@t/d/-/d-{v}.tgz"),
            shasum: Some("aa".into()),
            integrity: Some("sha512-x".into()),
            created: created.into(),
        };
        let entries = vec![
            e("1.0.0", "2026-01-01T00:00:00Z"),
            e("2.0.0-rc.1", "2026-02-01T00:00:00Z"),
            e("1.5.0", "2026-03-01T00:00:00Z"),
        ];
        assert_eq!(default_latest(&entries).as_deref(), Some("1.5.0"));
        let full = packument(
            "@t/d",
            &entries,
            &BTreeMap::new(),
            "2026-03-02T00:00:00Z",
            Some("# r"),
            "3-abc",
        );
        assert_eq!(full["dist-tags"]["latest"], "1.5.0");
        assert_eq!(full["versions"]["1.0.0"]["deprecated"], "old");
        assert_eq!(
            full["versions"]["1.5.0"]["dist"]["tarball"],
            "https://h/@t/d/-/d-1.5.0.tgz"
        );
        assert_eq!(full["time"]["created"], "2026-01-01T00:00:00Z");
        assert_eq!(full["readme"], "# r");
        assert_eq!(full["_rev"], "3-abc");
        let tags = BTreeMap::from([("latest".to_owned(), "1.0.0".to_owned())]);
        let small = abbreviated("@t/d", &entries, &tags, "m");
        assert_eq!(small["dist-tags"]["latest"], "1.0.0");
        assert!(small["versions"]["1.5.0"].get("scripts").is_none());
        assert_eq!(small["versions"]["1.5.0"]["dependencies"]["a"], "^1");
        assert_eq!(small["modified"], "m");
    }
}
