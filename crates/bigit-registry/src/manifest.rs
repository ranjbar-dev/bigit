//! Manifest parsing and validation (OCI image spec v1.1 and Docker Registry v2 schema 2).
//!
//! Accepted: OCI image manifests and indexes, Docker v2 schema 2 manifests and manifest
//! lists. Docker schema 1 is rejected. The parser checks the structure the registry relies
//! on (schema version, media type, descriptors with sha256 digests and sizes, caps on
//! counts and annotation sizes) and extracts everything the metadata needs: referenced
//! blobs and manifests, the `subject`, the artifact type and the image platform list.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::Digest;

pub const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
pub const OCI_INDEX: &str = "application/vnd.oci.image.index.v1+json";
pub const DOCKER_MANIFEST: &str = "application/vnd.docker.distribution.manifest.v2+json";
pub const DOCKER_LIST: &str = "application/vnd.docker.distribution.manifest.list.v2+json";
pub const OCI_CONFIG: &str = "application/vnd.oci.image.config.v1+json";
pub const DOCKER_CONFIG: &str = "application/vnd.docker.container.image.v1+json";
pub const OCI_EMPTY: &str = "application/vnd.oci.empty.v1+json";
const SCHEMA1: [&str; 2] = [
    "application/vnd.docker.distribution.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v1+prettyjws",
];

/// Largest manifest body (the OCI spec recommends accepting at least 4 MiB).
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
/// Most layers in an image manifest or manifests in an index.
pub const MAX_DESCRIPTORS: usize = 1000;
/// Largest serialized `annotations` object kept in the metadata.
pub const MAX_ANNOTATION_BYTES: usize = 16 * 1024;
/// Longest media type or artifact type.
pub const MAX_MEDIA_TYPE: usize = 255;

/// Why a manifest was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    /// Docker schema 1 or another media type BiGit does not store.
    #[error("unsupported manifest media type")]
    Unsupported,
    /// The body is not a valid manifest (the message says why).
    #[error("{0}")]
    Invalid(&'static str),
}

#[derive(Deserialize)]
struct RawDescriptor {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: i64,
    #[serde(rename = "artifactType")]
    artifact_type: Option<String>,
    annotations: Option<BTreeMap<String, String>>,
    platform: Option<RawPlatform>,
}

#[derive(Deserialize, Clone)]
struct RawPlatform {
    architecture: Option<String>,
    os: Option<String>,
    variant: Option<String>,
}

#[derive(Deserialize)]
struct RawManifest {
    #[serde(rename = "schemaVersion")]
    schema_version: Option<i64>,
    #[serde(rename = "mediaType")]
    media_type: Option<String>,
    #[serde(rename = "artifactType")]
    artifact_type: Option<String>,
    config: Option<RawDescriptor>,
    layers: Option<Vec<RawDescriptor>>,
    manifests: Option<Vec<RawDescriptor>>,
    subject: Option<RawDescriptor>,
    annotations: Option<BTreeMap<String, String>>,
}

/// A validated content descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub media_type: String,
    pub digest: Digest,
    pub size: i64,
    pub artifact_type: Option<String>,
    /// Serialized annotations (at most [`MAX_ANNOTATION_BYTES`]).
    pub annotations: Option<Value>,
    pub platform: Option<Platform>,
}

/// An image platform (index entries and image configs).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Platform {
    pub os: String,
    pub architecture: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// Image manifest or index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Index,
}

/// A parsed manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub media_type: String,
    pub kind: Kind,
    pub config: Option<Descriptor>,
    pub layers: Vec<Descriptor>,
    pub manifests: Vec<Descriptor>,
    pub subject: Option<Descriptor>,
    /// `artifactType`, or the config media type of an image manifest (the value the
    /// referrers API reports).
    pub artifact_type: Option<String>,
    pub annotations: Option<Value>,
}

impl Manifest {
    /// Every blob the manifest needs in the same repository (config then layers).
    pub fn blobs(&self) -> impl Iterator<Item = &Descriptor> {
        self.config.iter().chain(self.layers.iter())
    }

    /// Sum of the config and layer sizes (what the image occupies, without the manifest).
    pub fn content_size(&self) -> i64 {
        self.blobs().fold(0i64, |acc, d| acc.saturating_add(d.size))
    }
}

fn bounded(text: &str) -> Result<(), ManifestError> {
    if text.is_empty() || text.len() > MAX_MEDIA_TYPE || text.chars().any(char::is_control) {
        return Err(ManifestError::Invalid("invalid media type"));
    }
    Ok(())
}

fn annotations(raw: Option<BTreeMap<String, String>>) -> Result<Option<Value>, ManifestError> {
    let Some(map) = raw else { return Ok(None) };
    let value = serde_json::to_value(map).map_err(|_| ManifestError::Invalid("annotations"))?;
    if value.to_string().len() > MAX_ANNOTATION_BYTES {
        return Err(ManifestError::Invalid("annotations are too large"));
    }
    Ok(Some(value))
}

fn descriptor(raw: RawDescriptor) -> Result<Descriptor, ManifestError> {
    bounded(&raw.media_type)?;
    if let Some(t) = &raw.artifact_type {
        bounded(t)?;
    }
    let digest = raw
        .digest
        .parse::<Digest>()
        .map_err(|_| ManifestError::Invalid("descriptor digest must be a sha256 digest"))?;
    if raw.size < 0 {
        return Err(ManifestError::Invalid(
            "descriptor size must not be negative",
        ));
    }
    let platform = match raw.platform {
        Some(p) => Some(platform(p.os, p.architecture, p.variant)?),
        None => None,
    };
    Ok(Descriptor {
        media_type: raw.media_type,
        digest,
        size: raw.size,
        artifact_type: raw.artifact_type,
        annotations: annotations(raw.annotations)?,
        platform,
    })
}

fn short(text: Option<String>) -> Result<Option<String>, ManifestError> {
    match text {
        Some(t) if t.len() > 64 || t.chars().any(char::is_control) => {
            Err(ManifestError::Invalid("invalid platform"))
        }
        other => Ok(other),
    }
}

fn platform(
    os: Option<String>,
    architecture: Option<String>,
    variant: Option<String>,
) -> Result<Platform, ManifestError> {
    Ok(Platform {
        os: short(os)?.unwrap_or_default(),
        architecture: short(architecture)?.unwrap_or_default(),
        variant: short(variant)?.filter(|v| !v.is_empty()),
    })
}

/// Parse and validate a manifest body. `content_type` is the request's `Content-Type`;
/// when the body has a `mediaType` too, both must agree.
pub fn parse(content_type: Option<&str>, body: &[u8]) -> Result<Manifest, ManifestError> {
    if body.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::Invalid("manifest is too large"));
    }
    let content_type = content_type
        .map(|c| c.split(';').next().unwrap_or_default().trim())
        .filter(|c| !c.is_empty());
    if content_type.is_some_and(|c| SCHEMA1.contains(&c)) {
        return Err(ManifestError::Unsupported);
    }
    let raw: RawManifest =
        serde_json::from_slice(body).map_err(|_| ManifestError::Invalid("malformed manifest"))?;
    if let Some(m) = raw.media_type.as_deref()
        && SCHEMA1.contains(&m)
    {
        return Err(ManifestError::Unsupported);
    }
    if raw.schema_version != Some(2) {
        return Err(ManifestError::Unsupported);
    }
    let media_type = match (raw.media_type.as_deref(), content_type) {
        (Some(body), Some(header)) if body != header => {
            return Err(ManifestError::Invalid(
                "mediaType does not match the Content-Type header",
            ));
        }
        (Some(m), _) | (None, Some(m)) => m.to_owned(),
        (None, None) => return Err(ManifestError::Invalid("missing media type")),
    };
    let kind = match media_type.as_str() {
        OCI_MANIFEST | DOCKER_MANIFEST => Kind::Image,
        OCI_INDEX | DOCKER_LIST => Kind::Index,
        _ => return Err(ManifestError::Unsupported),
    };
    if media_type == DOCKER_MANIFEST || media_type == DOCKER_LIST {
        // Docker schema 2 has no artifact type or subject.
        if raw.artifact_type.is_some() || raw.subject.is_some() {
            return Err(ManifestError::Invalid(
                "Docker manifests cannot carry artifactType or subject",
            ));
        }
    }
    if let Some(t) = &raw.artifact_type {
        bounded(t)?;
    }
    let subject = raw.subject.map(descriptor).transpose()?;
    let manifest_annotations = annotations(raw.annotations)?;
    match kind {
        Kind::Image => {
            if raw.manifests.is_some() {
                return Err(ManifestError::Invalid(
                    "an image manifest cannot list manifests",
                ));
            }
            let config = descriptor(
                raw.config
                    .ok_or(ManifestError::Invalid("missing config descriptor"))?,
            )?;
            let layers = raw.layers.ok_or(ManifestError::Invalid("missing layers"))?;
            if layers.len() > MAX_DESCRIPTORS {
                return Err(ManifestError::Invalid("too many layers"));
            }
            let layers = layers
                .into_iter()
                .map(descriptor)
                .collect::<Result<Vec<_>, _>>()?;
            let artifact_type = raw
                .artifact_type
                .or_else(|| Some(config.media_type.clone()));
            Ok(Manifest {
                media_type,
                kind,
                config: Some(config),
                layers,
                manifests: Vec::new(),
                subject,
                artifact_type,
                annotations: manifest_annotations,
            })
        }
        Kind::Index => {
            if raw.config.is_some() || raw.layers.is_some() {
                return Err(ManifestError::Invalid(
                    "an index cannot have config or layers",
                ));
            }
            let manifests = raw
                .manifests
                .ok_or(ManifestError::Invalid("missing manifests"))?;
            if manifests.len() > MAX_DESCRIPTORS {
                return Err(ManifestError::Invalid("too many manifests"));
            }
            let manifests = manifests
                .into_iter()
                .map(descriptor)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Manifest {
                media_type,
                kind,
                config: None,
                layers: Vec::new(),
                manifests,
                subject,
                artifact_type: raw.artifact_type,
                annotations: manifest_annotations,
            })
        }
    }
}

/// Whether a media type names a manifest (for index entries that point at manifests).
pub fn is_manifest_type(media_type: &str) -> bool {
    matches!(
        media_type,
        OCI_MANIFEST | OCI_INDEX | DOCKER_MANIFEST | DOCKER_LIST
    )
}

/// Largest image config that is parsed for the summary.
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;
const MAX_LABELS: usize = 100;
const MAX_LABEL_BYTES: usize = 1024;

/// What the UI shows from an image config.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct ConfigSummary {
    pub architecture: Option<String>,
    pub os: Option<String>,
    pub variant: Option<String>,
    /// RFC 3339 creation time as the image builder wrote it.
    pub created: Option<String>,
    /// At most 100 labels; longer keys or values are dropped.
    pub labels: BTreeMap<String, String>,
}

/// Summarize an image config (`application/vnd.oci.image.config.v1+json` or Docker's
/// container config). `None` for other media types or invalid JSON.
pub fn config_summary(media_type: &str, body: &[u8]) -> Option<ConfigSummary> {
    if !(media_type == OCI_CONFIG || media_type == DOCKER_CONFIG) || body.len() > MAX_CONFIG_BYTES {
        return None;
    }
    #[derive(Deserialize)]
    struct Inner {
        #[serde(rename = "Labels")]
        labels: Option<BTreeMap<String, String>>,
    }
    #[derive(Deserialize)]
    struct Raw {
        architecture: Option<String>,
        os: Option<String>,
        variant: Option<String>,
        created: Option<String>,
        config: Option<Inner>,
    }
    let raw: Raw = serde_json::from_slice(body).ok()?;
    let clip = |s: Option<String>| s.filter(|v| v.len() <= 64 && !v.chars().any(char::is_control));
    let labels = raw
        .config
        .and_then(|c| c.labels)
        .unwrap_or_default()
        .into_iter()
        .filter(|(k, v)| k.len() <= MAX_LABEL_BYTES && v.len() <= MAX_LABEL_BYTES)
        .take(MAX_LABELS)
        .collect();
    Some(ConfigSummary {
        architecture: clip(raw.architecture),
        os: clip(raw.os),
        variant: clip(raw.variant),
        created: clip(raw.created),
        labels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d(n: u8) -> String {
        Digest::of(&[n]).to_string()
    }

    #[test]
    fn image_manifest() {
        let body = json!({
            "schemaVersion": 2,
            "mediaType": OCI_MANIFEST,
            "config": {"mediaType": OCI_CONFIG, "digest": d(1), "size": 10},
            "layers": [
                {"mediaType": "application/vnd.oci.image.layer.v1.tar+gzip", "digest": d(2), "size": 20}
            ],
            "annotations": {"org.opencontainers.image.title": "x"}
        })
        .to_string();
        let m = parse(Some(OCI_MANIFEST), body.as_bytes()).unwrap();
        assert_eq!(m.kind, Kind::Image);
        assert_eq!(m.blobs().count(), 2);
        assert_eq!(m.content_size(), 30);
        assert_eq!(m.artifact_type.as_deref(), Some(OCI_CONFIG));
        // The header may be absent when the body names the type.
        assert!(parse(None, body.as_bytes()).is_ok());
        assert!(matches!(
            parse(Some(DOCKER_MANIFEST), body.as_bytes()),
            Err(ManifestError::Invalid(_))
        ));
    }

    #[test]
    fn artifact_with_subject() {
        let body = json!({
            "schemaVersion": 2,
            "mediaType": OCI_MANIFEST,
            "artifactType": "application/vnd.example+type",
            "config": {"mediaType": OCI_EMPTY, "digest": d(1), "size": 2},
            "layers": [],
            "subject": {"mediaType": OCI_MANIFEST, "digest": d(3), "size": 100}
        })
        .to_string();
        let m = parse(Some(OCI_MANIFEST), body.as_bytes()).unwrap();
        assert_eq!(m.subject.unwrap().digest, Digest::of(&[3]));
        assert_eq!(
            m.artifact_type.as_deref(),
            Some("application/vnd.example+type")
        );
    }

    #[test]
    fn index() {
        let body = json!({
            "schemaVersion": 2,
            "mediaType": DOCKER_LIST,
            "manifests": [
                {"mediaType": DOCKER_MANIFEST, "digest": d(4), "size": 5,
                 "platform": {"os": "linux", "architecture": "arm64", "variant": "v8"}}
            ]
        })
        .to_string();
        let m = parse(Some(DOCKER_LIST), body.as_bytes()).unwrap();
        assert_eq!(m.kind, Kind::Index);
        let p = m.manifests[0].platform.clone().unwrap();
        assert_eq!((p.os.as_str(), p.architecture.as_str()), ("linux", "arm64"));
        assert!(m.artifact_type.is_none());
    }

    #[test]
    fn rejects() {
        let schema1 =
            json!({"schemaVersion": 1, "name": "x", "tag": "y", "fsLayers": []}).to_string();
        assert_eq!(
            parse(
                Some("application/vnd.docker.distribution.manifest.v1+prettyjws"),
                schema1.as_bytes()
            ),
            Err(ManifestError::Unsupported)
        );
        assert_eq!(
            parse(None, schema1.as_bytes()),
            Err(ManifestError::Unsupported)
        );
        for body in [
            json!({"schemaVersion": 2}),
            json!({"schemaVersion": 2, "mediaType": OCI_MANIFEST, "layers": []}),
            json!({"schemaVersion": 2, "mediaType": OCI_MANIFEST,
                   "config": {"mediaType": OCI_CONFIG, "digest": "sha512:abcd", "size": 1}, "layers": []}),
            json!({"schemaVersion": 2, "mediaType": OCI_MANIFEST,
                   "config": {"mediaType": OCI_CONFIG, "digest": d(1), "size": -1}, "layers": []}),
            json!({"schemaVersion": 2, "mediaType": OCI_INDEX, "manifests": [], "layers": []}),
            json!({"schemaVersion": 2, "mediaType": DOCKER_MANIFEST, "artifactType": "x",
                   "config": {"mediaType": DOCKER_CONFIG, "digest": d(1), "size": 1}, "layers": []}),
        ] {
            assert!(parse(None, body.to_string().as_bytes()).is_err(), "{body}");
        }
        assert!(parse(Some(OCI_MANIFEST), b"not json").is_err());
        assert!(parse(Some(OCI_MANIFEST), &vec![b' '; MAX_MANIFEST_BYTES + 1]).is_err());
        let many: Vec<_> = (0..=MAX_DESCRIPTORS)
            .map(|_| json!({"mediaType": "x", "digest": d(1), "size": 1}))
            .collect();
        let body = json!({"schemaVersion": 2, "mediaType": OCI_MANIFEST,
            "config": {"mediaType": OCI_CONFIG, "digest": d(1), "size": 1}, "layers": many});
        assert!(parse(None, body.to_string().as_bytes()).is_err());
    }

    #[test]
    fn config() {
        let body = json!({
            "architecture": "amd64", "os": "linux", "created": "2026-12-14T00:00:00Z",
            "config": {"Labels": {"maintainer": "team", "x": "y".repeat(2000)}}
        })
        .to_string();
        let s = config_summary(OCI_CONFIG, body.as_bytes()).unwrap();
        assert_eq!(s.architecture.as_deref(), Some("amd64"));
        assert_eq!(s.labels.len(), 1);
        assert!(config_summary("application/x", body.as_bytes()).is_none());
        assert!(config_summary(OCI_CONFIG, b"{").is_none());
    }
}
