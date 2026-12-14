//! Cosign verification input from a pushed signature manifest: the simple-signing payload,
//! the base64 signature annotation, trusted-key PEMs and legacy signature tags. A signature
//! may only verify for a payload that names the subject digest.
//!
//! Input: `payload \0 signature \0 pem \0 tag` (lossy UTF-8 except the payload).
#![no_main]

use bigit_registry::{
    Digest,
    cosign::{self, Check, PublicKey},
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut parts = data.splitn(4, |&b| b == 0);
    let payload = parts.next().unwrap_or_default();
    let signature = String::from_utf8_lossy(parts.next().unwrap_or_default());
    let pem = String::from_utf8_lossy(parts.next().unwrap_or_default());
    let tag = String::from_utf8_lossy(parts.next().unwrap_or_default());

    let subject = Digest::of(b"subject");
    let keys: Vec<PublicKey> = PublicKey::from_pem(&pem).into_iter().collect();
    for key in &keys {
        // A key's PEM form parses back to the same key.
        let again = PublicKey::from_pem(&key.to_pem()).expect("the PEM form parses");
        assert_eq!(again.fingerprint(), key.fingerprint());
        let _ = key.algorithm();
    }
    let matches = cosign::payload_matches(payload, &subject);
    match cosign::check(payload, &signature, &subject, &keys) {
        Check::Verified(i) => assert!(matches && i < keys.len()),
        Check::UnknownKey => assert!(matches),
        Check::Invalid => assert!(!matches),
    }

    if let Some((digest, suffix)) = cosign::legacy_subject(&tag) {
        assert!(matches!(suffix, "sig" | "att" | "sbom"));
        let canonical = cosign::legacy_tag(&digest, suffix);
        assert_eq!(cosign::legacy_subject(&canonical), Some((digest, suffix)));
    }
    let _ = cosign::is_supply_chain_artifact(Some(&tag), &[&signature]);
});
