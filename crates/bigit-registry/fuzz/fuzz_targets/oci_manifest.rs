//! OCI and Docker manifests and image configs as pushed to the registry. Accepted
//! manifests must hold only bounded, well-formed values.
//!
//! Input: one selector byte for the `Content-Type` header, then the body.
#![no_main]

use bigit_registry::{
    Digest,
    manifest::{
        self, DOCKER_CONFIG, DOCKER_LIST, DOCKER_MANIFEST, MAX_ANNOTATION_BYTES, MAX_DESCRIPTORS,
        MAX_MEDIA_TYPE, OCI_CONFIG, OCI_INDEX, OCI_MANIFEST,
    },
};
use libfuzzer_sys::fuzz_target;

const TYPES: [Option<&str>; 6] = [
    None,
    Some(OCI_MANIFEST),
    Some(OCI_INDEX),
    Some(DOCKER_MANIFEST),
    Some(DOCKER_LIST),
    Some("application/vnd.docker.distribution.manifest.v1+prettyjws"),
];

fn bounded(text: &str) {
    assert!(!text.is_empty() && text.len() <= MAX_MEDIA_TYPE);
    assert!(!text.chars().any(char::is_control));
}

fuzz_target!(|data: &[u8]| {
    let Some((&selector, body)) = data.split_first() else {
        return;
    };
    let content_type = TYPES[usize::from(selector) % TYPES.len()];
    if let Ok(m) = manifest::parse(content_type, body) {
        assert!(manifest::is_manifest_type(&m.media_type));
        assert!(m.layers.len() <= MAX_DESCRIPTORS && m.manifests.len() <= MAX_DESCRIPTORS);
        assert!(m.content_size() >= 0);
        if let Some(a) = &m.annotations {
            assert!(a.to_string().len() <= MAX_ANNOTATION_BYTES);
        }
        for d in m.blobs().chain(m.manifests.iter()).chain(m.subject.iter()) {
            bounded(&d.media_type);
            if let Some(t) = &d.artifact_type {
                bounded(t);
            }
            assert!(d.size >= 0);
            // Digests round-trip through their text form.
            assert_eq!(d.digest.to_string().parse::<Digest>().ok(), Some(d.digest));
            if let Some(a) = &d.annotations {
                assert!(a.to_string().len() <= MAX_ANNOTATION_BYTES);
            }
        }
        // Deterministic.
        assert_eq!(manifest::parse(content_type, body).ok(), Some(m));
    }
    for config_type in [OCI_CONFIG, DOCKER_CONFIG] {
        if let Some(summary) = manifest::config_summary(config_type, body) {
            assert!(summary.labels.len() <= 100);
        }
    }
});
