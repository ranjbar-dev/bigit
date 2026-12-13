#![forbid(unsafe_code)]

use bigit_git::{parse_gpg, parse_ssh};
use ssh_key::{Mpint, PublicKey, public::RsaPublicKey};

const SSH: &str = include_str!("public.pub");
const GPG: &str = include_str!("public.asc");

#[test]
fn canonical_public_keys_and_invalid_expiry() {
    let key = parse_ssh(
        " Device ",
        &format!("{} optional comment", SSH.trim()),
        None,
    )
    .unwrap();
    assert_eq!(key.title, "Device");
    assert_eq!(key.public_key, SSH.trim());
    assert!(key.fingerprint.starts_with("SHA256:"));
    assert!(parse_ssh("Device", SSH, Some("2001-01-01T00:00:00Z")).is_err());
    assert!(parse_ssh("Device", SSH, Some("invalid")).is_err());
    assert!(parse_ssh("Device", &format!("{SSH}{SSH}"), None).is_err());
    assert!(parse_ssh("Device", "ssh-dss invalid", None).is_err());
}

#[test]
fn rejects_undersized_rsa_even_with_sign_padding() {
    for size in [256, 383] {
        let e = Mpint::from_bytes(&[1, 0, 1]).unwrap();
        let n = Mpint::from_bytes(&vec![0xff; size]).unwrap();
        let key = PublicKey::new(RsaPublicKey::new(e, n).unwrap().into(), "");
        assert!(parse_ssh("Device", &key.to_openssh().unwrap(), None).is_err());
    }
}

#[test]
fn accepts_single_valid_user_certificate() {
    let cert = parse_gpg(GPG).unwrap();
    assert_eq!(cert.emails, ["key@example.test"]);
    assert_eq!(cert.key_id.len(), 16);
    assert!(
        cert.public_key
            .starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----")
    );
    assert!(parse_gpg(&format!("{GPG}{GPG}")).is_err());
    assert!(parse_gpg(&GPG.replace("PUBLIC", "PRIVATE")).is_err());
    assert!(parse_gpg("not a certificate").is_err());
}
