//! cosign signature verification with trusted public keys (REGISTRY.md "Signing").
//!
//! cosign stores a signature as an OCI image manifest whose layers have the media type
//! `application/vnd.dev.cosign.simplesigning.v1+json`. Each layer blob is a "simple
//! signing" JSON payload naming the signed manifest digest, and the layer annotation
//! `dev.cosignproject.cosign/signature` carries the base64 signature over the payload
//! bytes: ASN.1 DER ECDSA P-256 with SHA-256, or pure Ed25519. The signature manifest is
//! found either through the legacy tag `sha256-<hex>.sig` or as an OCI 1.1 referrer with
//! the artifact type `application/vnd.dev.cosign.artifact.sig.v1+json`.
//!
//! This module verifies that format with the RustCrypto `p256` and `ed25519-dalek`
//! implementations; keyless (Fulcio/Rekor) verification is out of scope.

use base64::{Engine, engine::general_purpose::STANDARD};
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::Digest;

/// Layer media type of a simple-signing payload.
pub const SIMPLE_SIGNING: &str = "application/vnd.dev.cosign.simplesigning.v1+json";
/// Artifact type of an OCI 1.1 cosign signature.
pub const SIGNATURE_ARTIFACT: &str = "application/vnd.dev.cosign.artifact.sig.v1+json";
/// Artifact type of an OCI 1.1 cosign attestation.
pub const ATTESTATION_ARTIFACT: &str = "application/vnd.dev.cosign.artifact.att.v1+json";
/// Layer annotation holding the base64 signature.
pub const SIGNATURE_ANNOTATION: &str = "dev.cosignproject.cosign/signature";
/// The `critical.type` of an image signature payload.
pub const PAYLOAD_TYPE: &str = "cosign container image signature";
/// Largest payload that is read and verified.
pub const MAX_PAYLOAD_BYTES: u64 = 64 * 1024;
/// Most signature layers inspected per signature manifest.
pub const MAX_SIGNATURES: usize = 32;
/// Largest accepted public key PEM.
pub const MAX_KEY_PEM: usize = 4096;

/// The legacy tag of the signature (`sig`), attestation (`att`) or SBOM (`sbom`) of
/// `digest`.
pub fn legacy_tag(digest: &Digest, suffix: &str) -> String {
    format!("sha256-{}.{suffix}", digest.hex())
}

/// The digest a legacy `sha256-<hex>.sig|att|sbom` tag refers to.
pub fn legacy_subject(tag: &str) -> Option<(Digest, &str)> {
    let rest = tag.strip_prefix("sha256-")?;
    let (hex, suffix) = rest.split_once('.')?;
    if !matches!(suffix, "sig" | "att" | "sbom") {
        return None;
    }
    format!("sha256:{hex}").parse().ok().map(|d| (d, suffix))
}

/// Whether a layer media type carries a signature, attestation or SBOM document (cosign
/// simple signing, a DSSE envelope, an in-toto statement, SPDX or CycloneDX as
/// `cosign attach sbom` writes them), never a file system a runtime unpacks.
pub fn is_signature_layer(media_type: &str) -> bool {
    let base = media_type.split(';').next().unwrap_or_default().trim();
    base == SIMPLE_SIGNING
        || base.starts_with("application/vnd.dsse.envelope")
        || base.starts_with("application/vnd.in-toto")
        || matches!(
            base,
            "text/spdx"
                | "text/spdx+json"
                | "text/spdx+xml"
                | "application/spdx+json"
                | "application/vnd.cyclonedx"
                | "application/vnd.cyclonedx+json"
                | "application/vnd.cyclonedx+xml"
                | "application/vnd.syft+json"
        )
}

/// Whether a config media type may accompany signature layers: the OCI empty descriptor,
/// the image config cosign's legacy `.sig`/`.att` images carry (with no file-system layers
/// it describes nothing a runtime can start), or a cosign or in-toto type. Any other type
/// (Helm, WebAssembly, …) selects a runtime of its own and disqualifies the manifest.
fn is_signature_config(media_type: &str) -> bool {
    matches!(
        media_type,
        crate::manifest::OCI_EMPTY | crate::manifest::OCI_CONFIG | crate::manifest::DOCKER_CONFIG
    ) || media_type.starts_with("application/vnd.dev.cosign.")
        || media_type.starts_with("application/vnd.in-toto")
}

/// Whether an image manifest is a cosign signature, attestation or SBOM artifact (such
/// pulls are never blocked by the signed-image policy and such manifests are not scanned).
///
/// Judged only by content a container runtime would act on: every layer must be a
/// signature or attestation document ([`is_signature_layer`]) and the config must not
/// select another runtime. The manifest's `artifactType` and its tag are never trusted:
/// anyone who can push can set them on a runnable image. Indexes are never artifacts
/// (each child manifest is judged on its own when it is pulled).
pub fn is_supply_chain_artifact(
    config_media_type: Option<&str>,
    layer_media_types: &[&str],
) -> bool {
    config_media_type.is_some_and(is_signature_config)
        && !layer_media_types.is_empty()
        && layer_media_types.iter().all(|m| is_signature_layer(m))
}

/// A trusted public key.
#[derive(Clone)]
pub enum PublicKey {
    EcdsaP256(p256::ecdsa::VerifyingKey),
    Ed25519(ed25519_dalek::VerifyingKey),
}

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.algorithm())
    }
}

/// The key is not a supported SPKI PEM public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unsupported or invalid public key (ECDSA P-256 or Ed25519 PEM expected)")]
pub struct InvalidKey;

impl PublicKey {
    /// Parse one `-----BEGIN PUBLIC KEY-----` block (as written by
    /// `cosign generate-key-pair` or `openssl pkey -pubout`).
    pub fn from_pem(pem: &str) -> Result<Self, InvalidKey> {
        let pem = pem.trim();
        if pem.len() > MAX_KEY_PEM
            || pem.matches("-----BEGIN").count() != 1
            || !pem.starts_with("-----BEGIN PUBLIC KEY-----")
        {
            return Err(InvalidKey);
        }
        if let Ok(k) = p256::ecdsa::VerifyingKey::from_public_key_pem(pem) {
            return Ok(Self::EcdsaP256(k));
        }
        <ed25519_dalek::VerifyingKey as ed25519_dalek::pkcs8::DecodePublicKey>::from_public_key_pem(
            pem,
        )
        .map(Self::Ed25519)
        .map_err(|_| InvalidKey)
    }

    /// `ecdsa-p256` or `ed25519`.
    pub fn algorithm(&self) -> &'static str {
        match self {
            Self::EcdsaP256(_) => "ecdsa-p256",
            Self::Ed25519(_) => "ed25519",
        }
    }

    fn spki_der(&self) -> Vec<u8> {
        match self {
            Self::EcdsaP256(k) => k
                .to_public_key_der()
                .map(|d| d.as_bytes().to_vec())
                .unwrap_or_default(),
            Self::Ed25519(k) => {
                // SubjectPublicKeyInfo for Ed25519 (RFC 8410): fixed 12-byte prefix.
                let mut der = vec![
                    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
                ];
                der.extend_from_slice(k.as_bytes());
                der
            }
        }
    }

    /// SHA-256 of the DER SubjectPublicKeyInfo, lowercase hex (shown in the UI and used to
    /// detect duplicate keys).
    pub fn fingerprint(&self) -> String {
        Sha256::digest(self.spki_der())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The canonical PEM (re-encoded, so stored keys never carry extra blocks or text).
    pub fn to_pem(&self) -> String {
        let body = STANDARD.encode(self.spki_der());
        let mut out = String::from("-----BEGIN PUBLIC KEY-----\n");
        for chunk in body.as_bytes().chunks(64) {
            out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            out.push('\n');
        }
        out.push_str("-----END PUBLIC KEY-----\n");
        out
    }

    /// Verify a base64 signature over `payload`.
    pub fn verify(&self, payload: &[u8], signature_b64: &str) -> bool {
        if signature_b64.len() > 1024 {
            return false;
        }
        let Ok(raw) = STANDARD.decode(signature_b64.trim()) else {
            return false;
        };
        match self {
            Self::EcdsaP256(key) => {
                use p256::ecdsa::signature::Verifier;
                p256::ecdsa::DerSignature::from_bytes(&raw)
                    .is_ok_and(|sig| key.verify(payload, &sig).is_ok())
            }
            Self::Ed25519(key) => ed25519_dalek::Signature::from_slice(&raw)
                .is_ok_and(|sig| key.verify_strict(payload, &sig).is_ok()),
        }
    }
}

#[derive(Deserialize)]
struct Payload {
    critical: Critical,
}
#[derive(Deserialize)]
struct Critical {
    image: Image,
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct Image {
    #[serde(rename = "docker-manifest-digest")]
    digest: String,
}

/// Whether a simple-signing payload is an image signature for `expected`.
pub fn payload_matches(payload: &[u8], expected: &Digest) -> bool {
    if payload.len() as u64 > MAX_PAYLOAD_BYTES {
        return false;
    }
    let Ok(p) = serde_json::from_slice::<Payload>(payload) else {
        return false;
    };
    p.critical.kind.eq_ignore_ascii_case(PAYLOAD_TYPE)
        && p.critical.image.digest.parse::<Digest>().ok() == Some(*expected)
}

/// The outcome of checking one signature layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Verified with the key at this index of the trusted list.
    Verified(usize),
    /// Well-formed signature for the digest, but no trusted key verifies it.
    UnknownKey,
    /// The payload names another digest or is malformed.
    Invalid,
}

/// Check one signature layer: the payload must name `subject` and a trusted key must
/// verify `signature_b64` over the payload bytes.
pub fn check(payload: &[u8], signature_b64: &str, subject: &Digest, keys: &[PublicKey]) -> Check {
    if !payload_matches(payload, subject) {
        return Check::Invalid;
    }
    keys.iter()
        .position(|k| k.verify(payload, signature_b64))
        .map_or(Check::UnknownKey, Check::Verified)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use p256::{
        ecdsa::{DerSignature, SigningKey, signature::Signer},
        elliptic_curve::Generate,
    };

    pub(crate) fn payload(digest: &Digest) -> Vec<u8> {
        serde_json::json!({
            "critical": {
                "identity": {"docker-reference": "registry.test/team/api"},
                "image": {"docker-manifest-digest": digest.to_string()},
                "type": PAYLOAD_TYPE
            },
            "optional": null
        })
        .to_string()
        .into_bytes()
    }

    fn ecdsa() -> (SigningKey, PublicKey) {
        let sk = SigningKey::generate();
        let pem = sk
            .verifying_key()
            .to_public_key_pem(p256::pkcs8::LineEnding::LF)
            .unwrap();
        (sk, PublicKey::from_pem(&pem).unwrap())
    }

    fn ed25519(seed: u8) -> (ed25519_dalek::SigningKey, PublicKey) {
        use ed25519_dalek::pkcs8::EncodePublicKey as _;
        let mut bytes: [u8; 32] = Sha256::digest(format!("test-seed-{seed}")).into();
        bytes[0] ^= seed;
        let sk = ed25519_dalek::SigningKey::from_bytes(&bytes);
        let pem = sk
            .verifying_key()
            .to_public_key_pem(ed25519_dalek::pkcs8::spki::der::pem::LineEnding::LF)
            .unwrap();
        (sk, PublicKey::from_pem(&pem).unwrap())
    }

    #[test]
    fn ecdsa_signatures() {
        let digest = Digest::of(b"manifest");
        let body = payload(&digest);
        let (sk, pk) = ecdsa();
        let (_, other) = ecdsa();
        let sig: DerSignature = sk.sign(&body);
        let b64 = STANDARD.encode(sig.as_bytes());
        assert_eq!(pk.algorithm(), "ecdsa-p256");
        assert_eq!(
            check(&body, &b64, &digest, std::slice::from_ref(&pk)),
            Check::Verified(0)
        );
        assert_eq!(
            check(&body, &b64, &digest, &[other.clone(), pk.clone()]),
            Check::Verified(1)
        );
        // Wrong key.
        assert_eq!(check(&body, &b64, &digest, &[other]), Check::UnknownKey);
        // Payload tampered after signing.
        let tampered = String::from_utf8(body.clone())
            .unwrap()
            .replace("registry.test", "registry.evil")
            .into_bytes();
        assert_eq!(
            check(&tampered, &b64, &digest, std::slice::from_ref(&pk)),
            Check::UnknownKey
        );
        // The payload names another manifest.
        assert_eq!(
            check(
                &body,
                &b64,
                &Digest::of(b"other"),
                std::slice::from_ref(&pk)
            ),
            Check::Invalid
        );
        // Garbage signatures.
        assert!(!pk.verify(&body, "@@@"));
        assert!(!pk.verify(&body, &STANDARD.encode([0u8; 64])));
        // PEM round trip keeps the fingerprint; the canonical PEM parses again.
        let again = PublicKey::from_pem(&pk.to_pem()).unwrap();
        assert_eq!(again.fingerprint(), pk.fingerprint());
        assert_eq!(pk.fingerprint().len(), 64);
    }

    #[test]
    fn ed25519_signatures() {
        use ed25519_dalek::Signer as _;
        let digest = Digest::of(b"manifest");
        let body = payload(&digest);
        let (sk, pk) = ed25519(1);
        let (_, other) = ed25519(2);
        assert_eq!(pk.algorithm(), "ed25519");
        let b64 = STANDARD.encode(sk.sign(&body).to_bytes());
        assert_eq!(
            check(&body, &b64, &digest, std::slice::from_ref(&pk)),
            Check::Verified(0)
        );
        assert_eq!(check(&body, &b64, &digest, &[other]), Check::UnknownKey);
        let again = PublicKey::from_pem(&pk.to_pem()).unwrap();
        assert_eq!(again.fingerprint(), pk.fingerprint());
    }

    #[test]
    fn keys_and_tags() {
        assert!(PublicKey::from_pem("").is_err());
        assert!(
            PublicKey::from_pem("-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----")
                .is_err()
        );
        let (_, pk) = ecdsa();
        let two = format!("{}{}", pk.to_pem(), pk.to_pem());
        assert!(PublicKey::from_pem(&two).is_err());
        let private = SigningKey::generate();
        let private_pem = p256::SecretKey::from(private.as_nonzero_scalar())
            .to_pkcs8_pem(p256::pkcs8::LineEnding::LF);
        if let Ok(p) = private_pem {
            assert!(PublicKey::from_pem(&p).is_err());
        }
        let digest = Digest::of(b"x");
        let tag = legacy_tag(&digest, "sig");
        assert_eq!(legacy_subject(&tag), Some((digest, "sig")));
        assert_eq!(legacy_subject("sha256-abc.sig"), None);
        assert_eq!(legacy_subject(&legacy_tag(&digest, "exe")), None);
    }

    #[test]
    fn supply_chain_is_judged_by_runnable_content_only() {
        use crate::manifest::{DOCKER_CONFIG, OCI_CONFIG, OCI_EMPTY};
        const TAR: &str = "application/vnd.oci.image.layer.v1.tar+gzip";
        // cosign's legacy `.sig` image, its OCI 1.1 referrer, attestations and SBOMs.
        assert!(is_supply_chain_artifact(
            Some(OCI_CONFIG),
            &[SIMPLE_SIGNING]
        ));
        assert!(is_supply_chain_artifact(
            Some(DOCKER_CONFIG),
            &[SIMPLE_SIGNING]
        ));
        assert!(is_supply_chain_artifact(Some(OCI_EMPTY), &[SIMPLE_SIGNING]));
        assert!(is_supply_chain_artifact(
            Some(OCI_CONFIG),
            &["application/vnd.dsse.envelope.v1+json"]
        ));
        assert!(is_supply_chain_artifact(
            Some("application/vnd.dev.cosign.artifact.sbom.v1+json"),
            &["text/spdx+json"]
        ));
        // A runnable image is not exempt whatever its artifactType claims: the type is not
        // even an input. File-system layers, a missing config or no layers disqualify.
        assert!(!is_supply_chain_artifact(Some(OCI_CONFIG), &[TAR]));
        assert!(!is_supply_chain_artifact(
            Some(OCI_CONFIG),
            &[TAR, SIMPLE_SIGNING]
        ));
        assert!(!is_supply_chain_artifact(Some(OCI_CONFIG), &[]));
        assert!(!is_supply_chain_artifact(None, &[SIMPLE_SIGNING]));
        // A config that selects another runtime (WebAssembly, Helm) disqualifies too.
        assert!(!is_supply_chain_artifact(
            Some("application/vnd.wasm.config.v0+json"),
            &[SIMPLE_SIGNING]
        ));
        assert!(!is_supply_chain_artifact(
            Some("application/vnd.cncf.helm.config.v1+json"),
            &[SIMPLE_SIGNING]
        ));
        assert!(!is_signature_layer(
            "application/vnd.oci.image.layer.v1.tar"
        ));
        assert!(!is_signature_layer("application/wasm"));
    }

    use p256::pkcs8::EncodePrivateKey as _;
}
