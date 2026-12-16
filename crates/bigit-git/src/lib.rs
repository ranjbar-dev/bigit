#![forbid(unsafe_code)]

pub mod checksum;
pub mod compare;
pub mod diff;
pub mod error;
mod exec;
pub mod merge;
pub mod openpgp;
pub mod position;
pub mod read;
pub mod remote;
pub mod repo;
pub mod signature;
pub mod suggest;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod write;
pub use error::Error;
pub use exec::path_valid as tree_path_valid;
pub use openpgp::{GpgKey, parse_gpg};
use ssh_key::{
    HashAlg, PublicKey,
    public::{EcdsaPublicKey, KeyData},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("invalid or unsupported public key")]
    Invalid,
    #[error("public key validation unavailable")]
    Unavailable,
}

pub struct SshKey {
    pub title: String,
    pub key_type: String,
    pub public_key: String,
    pub fingerprint: String,
    pub expiry: Option<i64>,
}

pub fn parse_ssh(title: &str, text: &str, expires: Option<&str>) -> Result<SshKey, KeyError> {
    use KeyError::Invalid;
    let title = title.trim();
    if title.is_empty()
        || title.chars().count() > 128
        || title.chars().any(char::is_control)
        || text.len() > 16384
        || text.trim().chars().any(char::is_control)
    {
        return Err(Invalid);
    }
    let expiry = expires
        .map(|s| {
            let date = OffsetDateTime::parse(s, &Rfc3339).map_err(|_| Invalid)?;
            if date <= OffsetDateTime::now_utc() {
                return Err(Invalid);
            }
            Ok(date.unix_timestamp())
        })
        .transpose()?;
    let mut key = PublicKey::from_openssh(text.trim()).map_err(|_| Invalid)?;
    let valid = match key.key_data() {
        KeyData::Ed25519(k) => ed25519_dalek::VerifyingKey::try_from(k).is_ok_and(|k| !k.is_weak()),
        KeyData::Ecdsa(k) => match k {
            EcdsaPublicKey::NistP256(_) => p256::ecdsa::VerifyingKey::try_from(k).is_ok(),
            EcdsaPublicKey::NistP384(_) => p384::ecdsa::VerifyingKey::try_from(k).is_ok(),
            EcdsaPublicKey::NistP521(_) => p521::ecdsa::VerifyingKey::try_from(k).is_ok(),
        },
        KeyData::Rsa(k) => {
            // SSH mpints may include sign padding. Check the significant bit count.
            let bytes = k.n().as_bytes();
            let n = bytes.strip_prefix(&[0]).unwrap_or(bytes);
            let bits = n.len() * 8 - n.first().ok_or(Invalid)?.leading_zeros() as usize;
            (3072..=8192).contains(&bits) && rsa::PublicKey::try_from(k).is_ok()
        }
        _ => false,
    };
    if !valid {
        return Err(Invalid);
    }
    key.set_comment("");
    Ok(SshKey {
        title: title.to_owned(),
        key_type: key.algorithm().to_string(),
        public_key: key.to_openssh().map_err(|_| Invalid)?,
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        expiry,
    })
}
