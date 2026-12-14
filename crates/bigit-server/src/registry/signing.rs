//! cosign signature verification with trusted public keys (REGISTRY.md "Signing").
//!
//! A manifest's signatures are the manifests tagged `sha256-<hex>.sig` (cosign's default)
//! and its OCI 1.1 referrers of type `application/vnd.dev.cosign.artifact.sig.v1+json`.
//! Each signature layer is a simple-signing payload whose descriptor carries the
//! base64 signature in the `dev.cosignproject.cosign/signature` annotation; a signature
//! counts when the payload names the manifest's digest and a key trusted for the project
//! (its own, an ancestor group's or the instance's) verifies it.
use super::oci::read_blob;
use bigit_db::{PgPool, registry::maintenance as db};
use bigit_registry::{
    Digest,
    cosign::{self, Check, PublicKey},
    manifest,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct SignatureManifest {
    #[serde(default)]
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    #[serde(rename = "mediaType")]
    media_type: String,
    digest: String,
    size: i64,
    #[serde(default)]
    annotations: std::collections::BTreeMap<String, String>,
}

/// The outcome of one signature manifest.
fn evaluate(
    keys: &[(i64, PublicKey)],
    subject: &Digest,
    layers: &[(Vec<u8>, String)],
) -> (bool, Option<i64>) {
    let public: Vec<PublicKey> = keys.iter().map(|(_, k)| k.clone()).collect();
    for (payload, signature) in layers {
        if let Check::Verified(i) = cosign::check(payload, signature, subject, &public) {
            return (true, Some(keys[i].0));
        }
    }
    (false, None)
}

/// Verify the signatures of `digest` in `repository` and record the result.
pub(crate) async fn verify(
    pool: &PgPool,
    repository: i64,
    project: i64,
    digest: &Digest,
) -> anyhow::Result<()> {
    let keys: Vec<(i64, PublicKey)> = db::trusted_keys(pool, project)
        .await?
        .into_iter()
        .filter_map(|k| {
            PublicKey::from_pem(&k.public_key_pem)
                .ok()
                .map(|p| (k.id, p))
        })
        .collect();
    let text = digest.to_string();
    let signatures = db::signature_manifests(
        pool,
        repository,
        &text,
        &cosign::legacy_tag(digest, "sig"),
        cosign::SIGNATURE_ARTIFACT,
        cosign::MAX_SIGNATURES as i64,
    )
    .await?;
    let mut results = Vec::with_capacity(signatures.len());
    for sig in signatures {
        let Ok(sig_digest) = sig.parse::<Digest>() else {
            continue;
        };
        let mut layers = Vec::new();
        if let Some(bytes) = read_blob(&sig_digest, manifest::MAX_MANIFEST_BYTES as u64).await?
            && let Ok(parsed) = serde_json::from_slice::<SignatureManifest>(&bytes)
        {
            for layer in parsed.layers.into_iter().take(cosign::MAX_SIGNATURES) {
                let Some(signature) = layer.annotations.get(cosign::SIGNATURE_ANNOTATION) else {
                    continue;
                };
                if layer.media_type != cosign::SIMPLE_SIGNING
                    || layer.size < 0
                    || layer.size as u64 > cosign::MAX_PAYLOAD_BYTES
                {
                    continue;
                }
                let Ok(payload_digest) = layer.digest.parse::<Digest>() else {
                    continue;
                };
                if let Some(payload) = read_blob(&payload_digest, cosign::MAX_PAYLOAD_BYTES).await?
                {
                    layers.push((payload, signature.clone()));
                }
            }
        }
        let (verified, key_id) = evaluate(&keys, digest, &layers);
        results.push(db::SignatureResult {
            sig_digest: sig,
            verified,
            key_id,
        });
    }
    db::record_signatures(pool, repository, &text, &results).await?;
    Ok(())
}
