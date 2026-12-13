#![forbid(unsafe_code)]
//! OpenPGP policy tests against real GnuPG-made certificates and `git commit -S` objects.
//! Fixtures come from `tests/pgp/generate.sh` (public keys and commits only).

use bigit_git::{
    openpgp::{CLOCK_SKEW_SECS, MAX_BYTES, parse_gpg_at},
    signature::{Proof, Reject, parse, verify_pgp_at},
};
use std::{fs, panic, path::PathBuf};

const DAY: u32 = 86400;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/pgp")
}
fn now() -> u32 {
    fs::read_to_string(dir().join("now.txt"))
        .unwrap()
        .trim()
        .parse::<u32>()
        .unwrap()
        + 60
}
fn key(name: &str) -> String {
    fs::read_to_string(dir().join("keys").join(format!("{name}.asc"))).unwrap()
}
fn commit(name: &str) -> (Vec<u8>, Vec<u8>) {
    let raw = fs::read(dir().join("commits").join(format!("{name}.raw"))).unwrap();
    match parse(&raw) {
        Proof::OpenPgp {
            signature, message, ..
        } => (signature, message),
        _ => panic!("{name} is not an OpenPGP-signed commit"),
    }
}
fn check(cert: &str, name: &str, at: u32) -> Result<String, Reject> {
    let (signature, message) = commit(name);
    verify_pgp_at(cert, &signature, &message, at)
}

#[test]
fn accepts_signing_certificates() {
    let now = now();
    for (name, email) in [
        ("ed", "ed@example.test"),
        ("rsa", "rsa@example.test"),
        ("p256", "p256@example.test"),
        ("sub", "sub@example.test"),
        ("other", "other@example.test"),
    ] {
        for variant in [name.to_owned(), format!("{name}.min")] {
            let cert = parse_gpg_at(&key(&variant), now)
                .unwrap_or_else(|_| panic!("{variant} must be accepted"));
            assert_eq!(cert.emails, [email]);
            assert_eq!(cert.key_id.len(), 16);
            assert_eq!(cert.fingerprint.len(), 40);
            assert!(cert.fingerprint.ends_with(&cert.key_id));
            // The stored minimal form parses again to the same certificate.
            let again = parse_gpg_at(&cert.public_key, now).unwrap();
            assert_eq!(again.fingerprint, cert.fingerprint);
            assert_eq!(again.public_key, cert.public_key);
        }
    }
}

#[test]
fn rejects_unacceptable_certificates() {
    let now = now();
    for name in ["rsa2k", "exp", "old", "rev", "soft", "subrev"] {
        for variant in [name.to_owned(), format!("{name}.min")] {
            assert!(
                parse_gpg_at(&key(&variant), now).is_err(),
                "{variant} must be rejected"
            );
        }
    }
    // A soft revocation only applies from its creation time on.
    assert!(parse_gpg_at(&key("soft"), now - 6 * DAY).is_ok());
    let ed = key("ed");
    // The re-armoring helper itself yields a valid certificate when nothing is changed.
    assert!(parse_gpg_at(&rearmor(&ed, false), now).is_ok());
    let bad = [
        format!("{ed}{}", key("other")),
        ed.replace("PUBLIC", "PRIVATE"),
        format!("{ed}trailing"),
        format!("leading{ed}"),
        format!("{ed}\n{}", " ".repeat(MAX_BYTES)),
        "not a certificate".to_owned(),
        String::new(),
        flip(&ed, ed.len() / 2),
        rearmor(&ed, true),
    ];
    for (i, text) in bad.iter().enumerate() {
        assert!(
            parse_gpg_at(text, now).is_err(),
            "case {i} must be rejected"
        );
    }
}

#[test]
fn verifies_valid_signatures() {
    let now = now();
    for name in ["ed", "rsa", "p256"] {
        let primary = parse_gpg_at(&key(name), now).unwrap();
        for cert in [key(name), key(&format!("{name}.min")), primary.public_key] {
            assert_eq!(check(&cert, name, now), Ok(primary.fingerprint.clone()));
        }
    }
    // The signing subkey made the signature, so its fingerprint is returned.
    let sub = parse_gpg_at(&key("sub"), now).unwrap();
    for cert in [key("sub"), key("sub.min"), sub.public_key] {
        let signer = check(&cert, "sub", now).unwrap();
        assert_eq!(signer.len(), 40);
        assert_ne!(signer, sub.fingerprint);
    }
    // Signed before the soft revocation and before expiry: still valid now.
    assert!(check(&key("soft"), "soft-before", now).is_ok());
    assert!(check(&key("old"), "old", now).is_ok());
    assert!(check(&key("old.min"), "old", now).is_ok());
    // Signed now with a one-day signature expiry.
    assert!(check(&key("ed"), "sigexp", now).is_ok());
}

#[test]
fn rejects_invalid_signatures() {
    let now = now();
    let cases = [
        ("ed", "ed-tampered", now, Reject::BadSignature),
        ("other", "ed", now, Reject::BadSignature),
        ("exp", "exp", now, Reject::NoValidKey),
        ("rev", "rev", now, Reject::NoValidKey),
        ("soft", "soft-after", now, Reject::NoValidKey),
        ("subrev", "subrev", now, Reject::NoValidKey),
        ("rsa2k", "rsa2k", now, Reject::NoValidKey),
        ("ed", "future", now, Reject::Future),
        ("ed", "sigexp", now + 2 * DAY, Reject::Expired),
        ("rsa", "sha1", now, Reject::WeakHash),
    ];
    for (cert, name, at, reject) in cases {
        for variant in [cert.to_owned(), format!("{cert}.min")] {
            assert_eq!(
                check(&key(&variant), name, at),
                Err(reject),
                "{variant}/{name}"
            );
        }
    }
    // Clock skew: a signature up to five minutes ahead is accepted.
    let (signature, message) = commit("ed");
    let ed = key("ed");
    // Fixture commits are signed within seconds of the recorded generation time.
    let made = now - 60;
    assert!(verify_pgp_at(&ed, &signature, &message, made + 30 - CLOCK_SKEW_SECS).is_ok());
    assert_eq!(
        verify_pgp_at(&ed, &signature, &message, made - CLOCK_SKEW_SECS - 61),
        Err(Reject::Future)
    );
    // A payload with one extra byte does not match.
    assert!(verify_pgp_at(&ed, &signature, &[message.as_slice(), b"x"].concat(), now).is_err());
    let text = String::from_utf8(signature.clone()).unwrap();
    // A corrupted armor body either fails to parse or no longer matches.
    let corrupted = flip(&text, text.len() / 2).into_bytes();
    assert!(matches!(
        verify_pgp_at(&ed, &corrupted, &message, now),
        Err(Reject::Malformed | Reject::BadSignature)
    ));
    let malformed = [
        [signature.as_slice(), b"garbage"].concat(),
        [signature.as_slice(), signature.as_slice()].concat(),
        [signature.as_slice(), &vec![b' '; MAX_BYTES]].concat(),
        text.replace("SIGNATURE", "MESSAGE").into_bytes(),
        Vec::new(),
    ];
    for (i, sig) in malformed.iter().enumerate() {
        assert_eq!(
            verify_pgp_at(&ed, sig, &message, now),
            Err(Reject::Malformed),
            "case {i}"
        );
    }
    // An unusable stored certificate never verifies.
    assert_eq!(
        verify_pgp_at("garbage", &signature, &message, now),
        Err(Reject::NoValidKey)
    );
}

/// Truncated and bit-flipped fixtures never panic out of either entry point.
#[test]
fn mutated_inputs_do_not_panic() {
    let now = now();
    let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |bound: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        usize::try_from(rng % bound as u64).unwrap()
    };
    let ed = key("ed");
    let (signature, message) = commit("sub");
    let sub = key("sub");
    for name in [
        "ed", "p256", "sub", "rev", "subrev", "exp", "old.min", "rsa.min",
    ] {
        let text = key(name);
        let bytes = text.as_bytes();
        let iterations = if name.starts_with("rsa") { 40 } else { 200 };
        for _ in 0..iterations {
            let mut mutated = bytes.to_vec();
            match next(3) {
                0 => mutated.truncate(next(bytes.len())),
                1 => mutated[next(bytes.len())] ^= 1 << next(8),
                _ => {
                    let i = next(bytes.len());
                    mutated[i] =
                        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/="
                            [next(65)];
                }
            }
            let text = String::from_utf8_lossy(&mutated);
            let outcome = panic::catch_unwind(|| {
                let _ = parse_gpg_at(&text, now);
                let _ = verify_pgp_at(&text, &signature, &message, now);
            });
            assert!(outcome.is_ok(), "panic escaped for a mutated {name}");
        }
    }
    for name in ["ed", "sub", "p256", "sigexp", "soft-before"] {
        let (sig, payload) = commit(name);
        let cert = if name == "sub" { &sub } else { &ed };
        for _ in 0..200 {
            let mut mutated = sig.clone();
            match next(2) {
                0 => mutated.truncate(next(sig.len())),
                _ => mutated[next(sig.len())] ^= 1 << next(8),
            }
            let outcome = panic::catch_unwind(|| verify_pgp_at(cert, &mutated, &payload, now));
            assert!(
                outcome.is_ok(),
                "panic escaped for a mutated {name} signature"
            );
        }
    }
}

fn flip(text: &str, at: usize) -> String {
    let mut bytes = text.as_bytes().to_vec();
    let i = (at..bytes.len())
        .find(|&i| bytes[i].is_ascii_alphanumeric())
        .unwrap();
    bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
    String::from_utf8(bytes).unwrap()
}

/// Re-armors a certificate, optionally retagging the primary key packet (6) as a secret
/// key packet (5) while keeping the public armor header.
fn rearmor(text: &str, secret: bool) -> String {
    let body: String = text
        .lines()
        .skip_while(|l| !l.is_empty())
        .skip(1)
        .take_while(|l| !l.starts_with('=') && !l.starts_with("-----"))
        .collect();
    let mut bytes = decode64(&body);
    if secret {
        bytes[0] = match bytes[0] {
            0x98..=0x9b => bytes[0] - 4,
            0xc6 => 0xc5,
            other => panic!("unexpected packet header {other:#x}"),
        };
    }
    format!(
        "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\n{}\n-----END PGP PUBLIC KEY BLOCK-----\n",
        encode64(&bytes)
    )
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
fn decode64(text: &str) -> Vec<u8> {
    let values: Vec<u32> = text
        .bytes()
        .filter(|b| *b != b'=')
        .map(|b| u32::try_from(B64.iter().position(|c| *c == b).unwrap()).unwrap())
        .collect();
    let mut out = Vec::new();
    for chunk in values.chunks(4) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0, |n, (i, v)| n | v << (18 - 6 * i));
        out.extend(&n.to_be_bytes()[1..chunk.len()]);
    }
    out
}
fn encode64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(B64[usize::try_from(n >> (18 - 6 * i) & 63).unwrap()])
            } else {
                '='
            });
        }
    }
    out.as_bytes()
        .chunks(64)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}
