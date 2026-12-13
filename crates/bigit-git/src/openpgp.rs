//! Pure-Rust OpenPGP certificate inspection and detached signature verification (rPGP).
//!
//! rPGP checks only the cryptography. Semantic validity is enforced here: algorithm and
//! hash policy, key flags, primary-key-binding back-signatures, expiry and revocation,
//! all judged at the relevant time (upload time for certificates, signature creation
//! time for signatures). Both entry points run untrusted input through rPGP, so they
//! also catch panics and report them as invalid input.
use crate::KeyError::{self, Invalid};
use pgp::ser::Serialize;
use pgp::{
    armor::{BlockType, Dearmor, DearmorOptions},
    composed::{
        ArmorOptions, Deserializable, SignedKeyDetails, SignedPublicKey, SignedPublicSubKey,
    },
    crypto::{hash::HashAlgorithm, public_key::PublicKeyAlgorithm},
    packet::{Packet, PacketParser, PublicKey, RevocationCode, Signature, SignatureType},
    types::{
        EcdsaPublicParams, EddsaLegacyPublicParams, ExpirationDuration, KeyDetails, PublicParams,
        SignedUser, Tag,
    },
};
use std::{io::Read, panic, time::SystemTime};

/// Input cap for armored certificates and signatures.
pub const MAX_BYTES: usize = 128 * 1024;
const BEGIN_KEY: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----";
const END_KEY: &str = "-----END PGP PUBLIC KEY BLOCK-----";
const BEGIN_SIG: &str = "-----BEGIN PGP SIGNATURE-----";
const END_SIG: &str = "-----END PGP SIGNATURE-----";
/// Signatures dated up to this far ahead of the server clock are accepted.
pub const CLOCK_SKEW_SECS: u32 = 5 * 60;

pub struct GpgKey {
    pub key_id: String,
    pub fingerprint: String,
    pub emails: Vec<String>,
    /// Minimal re-armored certificate: verified self-signatures and bound subkeys only.
    pub public_key: String,
}

/// Why a signature was not accepted. Every variant maps to the `bad` status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Reject {
    #[error("malformed signature")]
    Malformed,
    #[error("weak hash algorithm")]
    WeakHash,
    #[error("signature created in the future")]
    Future,
    #[error("signature expired")]
    Expired,
    #[error("no valid signing key in the certificate at signature time")]
    NoValidKey,
    #[error("signature does not verify")]
    BadSignature,
}

fn now() -> u32 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

/// Inspects one armored public certificate at the current time.
pub fn parse_gpg(text: &str) -> Result<GpgKey, KeyError> {
    parse_gpg_at(text, now())
}

/// Inspects one armored public certificate as of `now` (Unix seconds).
pub fn parse_gpg_at(text: &str, now: u32) -> Result<GpgKey, KeyError> {
    panic::catch_unwind(|| inspect(text, now)).unwrap_or(Err(Invalid))
}

/// Verifies an armored detached signature over `message` against one candidate
/// certificate and returns the fingerprint of the (sub)key that made it.
pub fn verify_pgp(cert: &str, signature: &[u8], message: &[u8]) -> Result<String, Reject> {
    verify_pgp_at(cert, signature, message, now())
}

/// As [`verify_pgp`], evaluated as of `now` (Unix seconds).
pub fn verify_pgp_at(
    cert: &str,
    signature: &[u8],
    message: &[u8],
    now: u32,
) -> Result<String, Reject> {
    panic::catch_unwind(|| verify(cert, signature, message, now)).unwrap_or(Err(Reject::Malformed))
}

/// Mirrors the former GnuPG policy: RSA 3072..=8192, ECDSA P-256/384/521, Ed25519, Ed448.
fn strong(key: &impl KeyDetails) -> bool {
    match (key.algorithm(), key.public_params()) {
        (PublicKeyAlgorithm::RSA | PublicKeyAlgorithm::RSASign, PublicParams::RSA(p)) => p
            .to_bytes()
            .ok()
            .and_then(|b| Some(u16::from_be_bytes([*b.first()?, *b.get(1)?])))
            // The first MPI is the modulus; its header holds the exact bit length.
            .is_some_and(|bits| (3072..=8192).contains(&bits)),
        (PublicKeyAlgorithm::ECDSA, PublicParams::ECDSA(p)) => matches!(
            p,
            EcdsaPublicParams::P256 { .. }
                | EcdsaPublicParams::P384 { .. }
                | EcdsaPublicParams::P521 { .. }
        ),
        (PublicKeyAlgorithm::EdDSALegacy, PublicParams::EdDSALegacy(p)) => {
            matches!(p, EddsaLegacyPublicParams::Ed25519 { .. })
        }
        (PublicKeyAlgorithm::Ed25519, PublicParams::Ed25519(_))
        | (PublicKeyAlgorithm::Ed448, PublicParams::Ed448(_)) => true,
        _ => false,
    }
}

fn created(sig: &Signature) -> Option<u32> {
    sig.created().map(|t| t.as_secs())
}

fn strong_hash(sig: &Signature) -> bool {
    !matches!(
        sig.hash_alg(),
        None | Some(
            HashAlgorithm::None
                | HashAlgorithm::Md5
                | HashAlgorithm::Sha1
                | HashAlgorithm::Ripemd160
        )
    )
}

fn alive(key_created: u32, expiry: Option<ExpirationDuration>, at: u32) -> bool {
    match expiry {
        Some(ExpirationDuration::Expiring { duration }) => {
            u64::from(at) < u64::from(key_created) + u64::from(duration.get())
        }
        _ => true,
    }
}

/// Hard revocations (no reason, compromised, unknown) invalidate every signature;
/// soft ones (superseded, retired) only signatures made at or after the revocation.
fn revoked_at(revocations: &[&Signature], at: u32) -> bool {
    revocations
        .iter()
        .any(|r| match r.revocation_reason_code() {
            Some(RevocationCode::KeySuperseded | RevocationCode::KeyRetired) => {
                created(r).is_some_and(|t| t <= at)
            }
            _ => true,
        })
}

/// The newest signature created at or before `at`.
fn newest_at<'a>(sigs: &[&'a Signature], at: u32) -> Option<&'a Signature> {
    sigs.iter()
        .copied()
        .filter(|s| created(s).is_some_and(|t| t <= at))
        .max_by_key(|s| created(s))
}

/// Cryptographically valid self-signatures, grouped per component.
struct Validated<'a> {
    primary: &'a PublicKey,
    /// Direct-key signatures and certifications of non-revoked user IDs.
    bindings: Vec<&'a Signature>,
    revocations: Vec<&'a Signature>,
    users: Vec<(&'a SignedUser, Vec<&'a Signature>)>,
    subkeys: Vec<(
        &'a SignedPublicSubKey,
        Vec<&'a Signature>,
        Vec<&'a Signature>,
    )>,
}

fn validate(cert: &SignedPublicKey) -> Validated<'_> {
    let primary = &cert.primary_key;
    let revocations = cert
        .details
        .revocation_signatures
        .iter()
        .filter(|s| s.typ() == Some(SignatureType::KeyRevocation) && s.verify_key(primary).is_ok())
        .collect();
    let mut bindings: Vec<&Signature> = cert
        .details
        .direct_signatures
        .iter()
        .filter(|s| {
            s.typ() == Some(SignatureType::Key) && strong_hash(s) && s.verify_key(primary).is_ok()
        })
        .collect();
    let mut users = Vec::new();
    for user in &cert.details.users {
        let own: Vec<&Signature> = user
            .signatures
            .iter()
            .filter(|s| {
                (s.typ() == Some(SignatureType::CertRevocation) || strong_hash(s))
                    && s.verify_certification(primary, Tag::UserId, &user.id)
                        .is_ok()
            })
            .collect();
        // The newest self-signature decides: a certification revocation drops the user ID.
        let Some(latest) = own.iter().copied().max_by_key(|s| created(s)) else {
            continue;
        };
        if latest.typ() == Some(SignatureType::CertRevocation) {
            continue;
        }
        let certs: Vec<&Signature> = own
            .into_iter()
            .filter(|s| s.typ() != Some(SignatureType::CertRevocation))
            .collect();
        bindings.extend(certs.iter().copied());
        users.push((user, certs));
    }
    let mut subkeys = Vec::new();
    for sub in &cert.public_subkeys {
        let mut binds = Vec::new();
        let mut revokes = Vec::new();
        for s in &sub.signatures {
            match s.typ() {
                Some(SignatureType::SubkeyRevocation)
                    if s.verify_subkey_binding(primary, &sub.key).is_ok() =>
                {
                    revokes.push(s);
                }
                Some(SignatureType::SubkeyBinding)
                    if strong_hash(s) && s.verify_subkey_binding(primary, &sub.key).is_ok() =>
                {
                    // A signing subkey must cross-certify its primary (back-signature).
                    let backsig = || {
                        s.embedded_signature().is_some_and(|b| {
                            b.typ() == Some(SignatureType::KeyBinding)
                                && strong_hash(b)
                                && b.verify_primary_key_binding(&sub.key, primary).is_ok()
                        })
                    };
                    if !s.key_flags().sign() || backsig() {
                        binds.push(s);
                    }
                }
                _ => (),
            }
        }
        if !binds.is_empty() {
            subkeys.push((sub, binds, revokes));
        }
    }
    Validated {
        primary,
        bindings,
        revocations,
        users,
        subkeys,
    }
}

/// Same address rules as before the rPGP migration: `Name <addr>` or a bare address.
fn email(uid: &[u8]) -> Option<String> {
    let raw = std::str::from_utf8(uid).ok()?.trim();
    let address = raw
        .strip_suffix('>')
        .and_then(|s| s.rsplit_once('<'))
        .map_or(raw, |(_, v)| v);
    (address.len() <= 254
        && address.matches('@').count() == 1
        && !address.contains(['\\', '<', '>'])
        && !address.chars().any(char::is_whitespace))
    .then(|| address.to_ascii_lowercase())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02X}");
            s
        })
}

/// Strictly dearmors exactly one block of the expected type, capped at [`MAX_BYTES`].
fn dearmor(text: &str, begin: &str, end: &str, typ: BlockType) -> Option<Vec<u8>> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let text = text.trim();
    let body = text.strip_prefix(begin)?.strip_suffix(end)?;
    if body.contains("-----") || body.contains('\0') {
        return None;
    }
    let options = DearmorOptions::new().set_limit(MAX_BYTES);
    let mut reader = Dearmor::with_options(text.as_bytes(), options);
    reader.read_header().ok()?;
    if reader.typ != Some(typ) {
        return None;
    }
    let mut bytes = Vec::new();
    reader
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_BYTES).then_some(bytes)
}

/// Exactly one public certificate and no secret key material or foreign packets.
fn read_cert(text: &str) -> Option<SignedPublicKey> {
    let bytes = dearmor(text, BEGIN_KEY, END_KEY, BlockType::PublicKey)?;
    let mut primaries = 0;
    for (i, packet) in PacketParser::new(&bytes[..]).enumerate() {
        match packet.ok()? {
            Packet::PublicKey(_) if i == 0 => primaries += 1,
            Packet::PublicSubkey(_)
            | Packet::Signature(_)
            | Packet::UserId(_)
            | Packet::UserAttribute(_)
            | Packet::Trust(_)
            | Packet::Marker(_)
            | Packet::Padding(_) => (),
            _ => return None,
        }
    }
    if primaries != 1 {
        return None;
    }
    let mut certs = SignedPublicKey::from_bytes_many(&bytes[..]).ok()?;
    let cert = certs.next()?.ok()?;
    certs.next().is_none().then_some(cert)
}

fn inspect(text: &str, now: u32) -> Result<GpgKey, KeyError> {
    let cert = read_cert(text).ok_or(Invalid)?;
    let v = validate(&cert);
    let primary = v.primary;
    let key_created = primary.created_at().as_secs();
    if !strong(primary) || key_created > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(Invalid);
    }
    if revoked_at(&v.revocations, now) {
        return Err(Invalid);
    }
    let binding = newest_at(&v.bindings, now).ok_or(Invalid)?;
    if !alive(key_created, binding.key_expiration_time(), now) {
        return Err(Invalid);
    }
    let mut can_sign = binding.key_flags().sign();
    let mut kept = Vec::with_capacity(v.subkeys.len());
    for (sub, binds, revokes) in &v.subkeys {
        let usable = newest_at(binds, now).is_some_and(|b| {
            b.key_flags().sign()
                && !revoked_at(revokes, now)
                && alive(sub.key.created_at().as_secs(), b.key_expiration_time(), now)
        });
        if usable {
            // As before: a weak signing subkey rejects the whole certificate.
            if !strong(&sub.key) {
                return Err(Invalid);
            }
            can_sign = true;
        }
        let sigs = binds.iter().chain(revokes).map(|s| (*s).clone()).collect();
        kept.push(SignedPublicSubKey::new(sub.key.clone(), sigs));
    }
    let mut emails: Vec<String> = v
        .users
        .iter()
        .filter_map(|(u, _)| email(u.id.id()))
        .collect();
    emails.sort_unstable();
    emails.dedup();
    if !can_sign || emails.is_empty() || emails.len() > 64 {
        return Err(Invalid);
    }
    let direct = cert
        .details
        .direct_signatures
        .iter()
        .filter(|s| v.bindings.iter().any(|b| std::ptr::eq(*b, *s)))
        .cloned()
        .collect();
    let users = v
        .users
        .iter()
        .map(|(u, sigs)| SignedUser::new(u.id.clone(), sigs.iter().map(|s| (*s).clone()).collect()))
        .collect();
    let revocations = v.revocations.iter().map(|s| (*s).clone()).collect();
    let minimal = SignedPublicKey::new(
        primary.clone(),
        SignedKeyDetails::new(revocations, direct, users, Vec::new()),
        kept,
    );
    let public_key = minimal
        .to_armored_string(ArmorOptions::default())
        .map_err(|_| Invalid)?;
    let fingerprint = hex(primary.fingerprint().as_bytes());
    let key_id = hex(primary.legacy_key_id().as_ref());
    if key_id.len() != 16 || !matches!(fingerprint.len(), 40 | 64) {
        return Err(Invalid);
    }
    Ok(GpgKey {
        key_id,
        fingerprint,
        emails,
        public_key,
    })
}

fn read_signature(signature: &[u8]) -> Option<Signature> {
    let text = std::str::from_utf8(signature).ok()?;
    let bytes = dearmor(text, BEGIN_SIG, END_SIG, BlockType::Signature)?;
    let mut packets = PacketParser::new(&bytes[..]);
    let Packet::Signature(sig) = packets.next()?.ok()? else {
        return None;
    };
    packets.next().is_none().then_some(sig)
}

fn verify(cert: &str, signature: &[u8], message: &[u8], now: u32) -> Result<String, Reject> {
    let sig = read_signature(signature).ok_or(Reject::Malformed)?;
    if !matches!(sig.typ(), Some(SignatureType::Binary | SignatureType::Text)) {
        return Err(Reject::Malformed);
    }
    if !strong_hash(&sig) {
        return Err(Reject::WeakHash);
    }
    let at = created(&sig).ok_or(Reject::Malformed)?;
    if at > now.saturating_add(CLOCK_SKEW_SECS) {
        return Err(Reject::Future);
    }
    if !alive(at, sig.signature_expiration_time(), now) {
        return Err(Reject::Expired);
    }
    let cert = read_cert(cert).ok_or(Reject::NoValidKey)?;
    let v = validate(&cert);
    let primary = v.primary;
    let key_created = primary.created_at().as_secs();
    if key_created > at || revoked_at(&v.revocations, at) {
        return Err(Reject::NoValidKey);
    }
    let binding = newest_at(&v.bindings, at).ok_or(Reject::NoValidKey)?;
    if !alive(key_created, binding.key_expiration_time(), at) {
        return Err(Reject::NoValidKey);
    }
    let mut tried = false;
    if binding.key_flags().sign() && strong(primary) {
        tried = true;
        if sig.verify(primary, message).is_ok() {
            return Ok(hex(primary.fingerprint().as_bytes()));
        }
    }
    for (sub, binds, revokes) in &v.subkeys {
        let key = &sub.key;
        let sub_created = key.created_at().as_secs();
        let Some(b) = newest_at(binds, at) else {
            continue;
        };
        if !b.key_flags().sign()
            || sub_created > at
            || revoked_at(revokes, at)
            || !alive(sub_created, b.key_expiration_time(), at)
            || !strong(key)
        {
            continue;
        }
        tried = true;
        if sig.verify(key, message).is_ok() {
            return Ok(hex(key.fingerprint().as_bytes()));
        }
    }
    Err(if tried {
        Reject::BadSignature
    } else {
        Reject::NoValidKey
    })
}
