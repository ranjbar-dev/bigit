#![forbid(unsafe_code)]

use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::SaltString,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use qrcode::{QrCode, render::svg};
use rand_core::{OsRng, RngCore};
use secrecy::{ExposeSecret, SecretBox, SecretString};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, LazyLock},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use totp_rs::{Algorithm as TotpAlgorithm, TOTP};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid password")]
    Password,
    #[error("cryptographic operation failed")]
    Crypto,
    #[error("password verification capacity exhausted")]
    Busy,
}

pub fn digest(input: &str) -> [u8; 32] {
    Sha256::digest(input.as_bytes()).into()
}
pub fn matches_hash(input: &str, expected: &[u8]) -> bool {
    bool::from(digest(input).as_slice().ct_eq(expected))
}

/// HMAC-SHA256 of `data` under `key` (webhook signatures).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], Error> {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).map_err(|_| Error::Crypto)?;
    mac.update(data);
    Ok(mac.finalize().into_bytes().into())
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut buf = [0; N];
    OsRng.try_fill_bytes(&mut buf).map_err(|_| Error::Crypto)?;
    Ok(buf)
}

pub fn token() -> Result<SecretString, Error> {
    Ok(URL_SAFE_NO_PAD.encode(random::<32>()?).into())
}

/// Prefixes of the typed secrets BGit issues (personal, MCP, project and deploy tokens, CI job,
/// runner and runner registration tokens, trigger tokens).
pub const TOKEN_PREFIXES: [&str; 8] = [
    "bgt_", "bgm_", "bgp_", "bgd_", "bgj_", "bgr_", "bgrt_", "bgtt_",
];

/// A typed secret: `prefix`, 43 base62 characters (256 bits of entropy) and the CRC32 of
/// those characters as 8 hex digits, so leaked tokens are easy to detect and scan for.
pub fn prefixed_token(prefix: &str) -> Result<SecretString, Error> {
    if !TOKEN_PREFIXES.contains(&prefix) {
        return Err(Error::Crypto);
    }
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut bytes = digest(token()?.expose_secret());
    let mut chars = [0u8; 43];
    for digit in chars.iter_mut().rev() {
        let mut carry = 0u16;
        for byte in &mut bytes {
            let current = (carry << 8) | u16::from(*byte);
            *byte = (current / 62) as u8;
            carry = current % 62;
        }
        *digit = ALPHABET[carry as usize];
    }
    let payload = std::str::from_utf8(&chars).map_err(|_| Error::Crypto)?;
    Ok(format!("{prefix}{payload}{:08x}", crc32fast::hash(&chars)).into())
}

pub fn recovery_codes() -> Result<Vec<String>, Error> {
    (0..10)
        .map(|_| Ok(URL_SAFE_NO_PAD.encode(random::<16>()?)))
        .collect()
}

// Sorted SHA-256 digests of the top 100,000 breached passwords. See ../BLOCKLIST.md.
fn permitted(password: &str) -> bool {
    static DENY: &[u8; 3_200_000] = include_bytes!("../blocked.sha256");
    if !(12..=128).contains(&password.chars().count()) {
        return false;
    }
    let hash = digest(password);
    let (rows, _) = DENY.as_slice().as_chunks::<32>();
    rows.binary_search(&hash).is_err()
}

fn algorithm() -> Result<Argon2<'static>, Error> {
    let params = Params::new(65536, 3, 1, None).map_err(|_| Error::Crypto)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn phc(password: &str) -> Result<SecretString, Error> {
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| Error::Crypto)?;
    let hash = algorithm()?
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| Error::Crypto)?;
    Ok(hash.to_string().into())
}

async fn bounded<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    static LIMIT: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));
    let permit = LIMIT.clone().try_acquire_owned().map_err(|_| Error::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        task()
    })
    .await
    .map_err(|_| Error::Crypto)?
}

pub async fn hash_password(password: SecretString) -> Result<SecretString, Error> {
    if !permitted(password.expose_secret()) {
        return Err(Error::Password);
    }
    bounded(move || phc(password.expose_secret())).await
}

pub struct Verification {
    pub valid: bool,
    pub replacement: Option<SecretString>,
}

pub async fn verify_password(
    password: SecretString,
    encoded: Option<SecretString>,
) -> Result<Verification, Error> {
    bounded(move || {
        let Some(encoded) = encoded else {
            // Same algorithm, memory and time parameters as the real account path.
            let _dummy = phc(password.expose_secret())?;
            return Ok(Verification {
                valid: false,
                replacement: None,
            });
        };
        let parsed = PasswordHash::new(encoded.expose_secret()).map_err(|_| Error::Crypto)?;
        let argon = algorithm()?;
        let valid = argon
            .verify_password(password.expose_secret().as_bytes(), &parsed)
            .is_ok();
        let stale = parsed.algorithm.as_str() != "argon2id"
            || parsed.version != Some(19)
            || parsed.params.get_decimal("m") != Some(65536)
            || parsed.params.get_decimal("t") != Some(3)
            || parsed.params.get_decimal("p") != Some(1);
        let replacement = if valid && stale {
            Some(phc(password.expose_secret())?)
        } else {
            None
        };
        Ok(Verification { valid, replacement })
    })
    .await
}

/// The instance master key (SECURITY.md §5). During a key rotation it may also hold the
/// previous key: values are always sealed with the current key, and opened with the
/// current key first and then with the previous one, so rows not yet re-sealed by
/// `bigit-admin rotate-key` and sealed links already sent stay readable. Tokens derived
/// with HMAC always use the current key.
pub struct MasterKey {
    current: SecretBox<[u8; 32]>,
    previous: Option<SecretBox<[u8; 32]>>,
}

const UNSUBSCRIBE: &str = "bigit:v1:unsubscribe";

/// The decoded content of a valid unsubscribe token.
#[derive(Debug, PartialEq, Eq)]
pub struct Unsubscribe {
    pub user_id: i64,
    pub target_type: &'static str,
    pub target_id: i64,
}

impl MasterKey {
    pub fn generate() -> Result<Self, Error> {
        Ok(Self::from_bytes(random()?))
    }
    fn from_bytes(key: [u8; 32]) -> Self {
        Self {
            current: SecretBox::new(Box::new(key)),
            previous: None,
        }
    }
    /// Reads a 32-byte key file (blocking).
    pub fn read_file(path: &std::path::Path) -> Result<Self, Error> {
        let raw = std::fs::read(path).map_err(|_| Error::Crypto)?;
        let key: [u8; 32] = raw.try_into().map_err(|_| Error::Crypto)?;
        Ok(Self::from_bytes(key))
    }
    /// Writes a new random 32-byte key to `path`, which must not exist (mode 0600 on Unix).
    pub fn create_file(path: &std::path::Path) -> Result<(), Error> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let key = SecretBox::new(Box::new(random::<32>()?));
        let mut file = options.open(path).map_err(|_| Error::Crypto)?;
        file.write_all(key.expose_secret())
            .and_then(|()| file.sync_all())
            .map_err(|_| Error::Crypto)
    }
    /// Adds `previous` as the fallback key for opening values (a key ring for rotation).
    pub fn with_previous(mut self, previous: MasterKey) -> Self {
        self.previous = Some(previous.current);
        self
    }
    /// Whether both keys hold the same bytes (refused by a rotation).
    pub fn same_key(&self, other: &MasterKey) -> bool {
        bool::from(
            self.current
                .expose_secret()
                .ct_eq(other.current.expose_secret()),
        )
    }
    pub fn invite_token(&self, nonce: &str) -> Result<SecretString, Error> {
        self.derive_token(b"bigit:v1:invite:", nonce)
    }
    pub fn reset_token(&self, nonce: &str) -> Result<SecretString, Error> {
        self.derive_token(b"bigit:v1:password_reset:", nonce)
    }
    pub fn email_token(&self, nonce: &str) -> Result<SecretString, Error> {
        self.derive_token(b"bigit:v1:email_change:", nonce)
    }
    pub fn seal_previous_address(&self, job: i64, address: &str) -> Result<String, Error> {
        let bytes = self.encrypt(&format!("jobs:payload:{job}"), address.as_bytes())?;
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }
    pub fn previous_address(&self, job: i64, ciphertext: &str) -> Result<SecretString, Error> {
        let bytes = URL_SAFE_NO_PAD
            .decode(ciphertext)
            .map_err(|_| Error::Crypto)?;
        let value = self.decrypt(&format!("jobs:payload:{job}"), &bytes)?;
        String::from_utf8(value)
            .map(SecretString::from)
            .map_err(|_| Error::Crypto)
    }
    /// A stateless one-click unsubscribe token for `user` from one issue or merge request,
    /// valid until `expires` (Unix seconds). The payload is sealed with the master key under
    /// its own associated data, so the token is opaque, cannot be forged or altered, and is
    /// accepted for nothing else.
    pub fn seal_unsubscribe(
        &self,
        user: i64,
        target_type: &str,
        target: i64,
        expires: i64,
    ) -> Result<SecretString, Error> {
        if !matches!(target_type, "issue" | "mr") {
            return Err(Error::Crypto);
        }
        let plain = format!("{user}:{target_type}:{target}:{expires}");
        let bytes = self.encrypt(UNSUBSCRIBE, plain.as_bytes())?;
        Ok(URL_SAFE_NO_PAD.encode(bytes).into())
    }
    /// Open an unsubscribe token; `None` if it is malformed, forged or expired at `now`.
    pub fn open_unsubscribe(&self, token: &str, now: i64) -> Option<Unsubscribe> {
        if token.len() > 160 {
            return None;
        }
        let bytes = URL_SAFE_NO_PAD.decode(token).ok()?;
        let plain = String::from_utf8(self.decrypt(UNSUBSCRIBE, &bytes).ok()?).ok()?;
        let mut parts = plain.split(':');
        let user = parts.next()?.parse().ok()?;
        let target_type = match parts.next()? {
            "issue" => "issue",
            "mr" => "mr",
            _ => return None,
        };
        let target_id = parts.next()?.parse().ok()?;
        let expires: i64 = parts.next()?.parse().ok()?;
        if parts.next().is_some() || expires <= now {
            return None;
        }
        Some(Unsubscribe {
            user_id: user,
            target_type,
            target_id,
        })
    }
    /// Seal a value for an encrypted `_enc` column (SECURITY.md §5): XChaCha20-Poly1305
    /// with the associated data `table:column:row_id`, so a ciphertext cannot be moved to
    /// another row or column.
    pub fn seal_column(
        &self,
        table: &str,
        column: &str,
        row: i64,
        plain: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.encrypt(&format!("{table}:{column}:{row}"), plain)
    }
    /// Open a value sealed by [`MasterKey::seal_column`] for the same table, column and row.
    pub fn open_column(
        &self,
        table: &str,
        column: &str,
        row: i64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.decrypt(&format!("{table}:{column}:{row}"), sealed)
    }
    fn derive_token(&self, domain: &[u8], nonce: &str) -> Result<SecretString, Error> {
        use hmac::{Hmac, Mac};
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.current.expose_secret())
            .map_err(|_| Error::Crypto)?;
        mac.update(domain);
        mac.update(nonce.as_bytes());
        Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()).into())
    }
    /// Loads `BIGIT__SECRET_KEY_FILE`, plus `BIGIT__SECRET_KEY_PREVIOUS_FILE` as the
    /// fallback key while a rotation is in progress (docs/admin/KEY_ROTATION.md).
    pub async fn load() -> Result<Self, Error> {
        let path = std::env::var_os("BIGIT__SECRET_KEY_FILE").ok_or(Error::Crypto)?;
        let previous = std::env::var_os("BIGIT__SECRET_KEY_PREVIOUS_FILE");
        tokio::task::spawn_blocking(move || {
            let key = Self::read_file(path.as_ref())?;
            match previous {
                Some(p) => {
                    let previous = Self::read_file(p.as_ref())?;
                    if key.same_key(&previous) {
                        return Err(Error::Crypto);
                    }
                    Ok(key.with_previous(previous))
                }
                None => Ok(key),
            }
        })
        .await
        .map_err(|_| Error::Crypto)?
    }
    fn cipher(key: &SecretBox<[u8; 32]>) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(key.expose_secret().into())
    }
    fn encrypt(&self, associated: &str, plain: &[u8]) -> Result<Vec<u8>, Error> {
        let nonce = random::<24>()?;
        let data = Self::cipher(&self.current)
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plain,
                    aad: associated.as_bytes(),
                },
            )
            .map_err(|_| Error::Crypto)?;
        let mut result = Vec::with_capacity(25 + data.len());
        result.push(1);
        result.extend_from_slice(&nonce);
        result.extend_from_slice(&data);
        Ok(result)
    }
    fn decrypt(&self, associated: &str, bytes: &[u8]) -> Result<Vec<u8>, Error> {
        if bytes.len() < 41 || bytes[0] != 1 {
            return Err(Error::Crypto);
        }
        let open = |key: &SecretBox<[u8; 32]>| {
            Self::cipher(key).decrypt(
                XNonce::from_slice(&bytes[1..25]),
                Payload {
                    msg: &bytes[25..],
                    aad: associated.as_bytes(),
                },
            )
        };
        // AEAD authentication identifies the key: a value sealed with the other key never
        // opens (probability 2^-128), so trying the previous key second is safe.
        open(&self.current)
            .or_else(|e| self.previous.as_ref().map_or(Err(e), open))
            .map_err(|_| Error::Crypto)
    }
    pub async fn enroll(&self, id: i64, username: String) -> Result<Enrollment, Error> {
        let raw = random::<20>()?;
        let encrypted = self.encrypt(&format!("users:totp_secret_enc:{id}"), &raw)?;
        tokio::task::spawn_blocking(move || {
            let uri = totp(raw.to_vec(), username)?.get_url();
            let svg = QrCode::new(&uri)
                .map_err(|_| Error::Crypto)?
                .render::<svg::Color>()
                .build();
            Ok(Enrollment {
                uri,
                svg,
                encrypted,
            })
        })
        .await
        .map_err(|_| Error::Crypto)?
    }
    pub fn check_step(&self, id: i64, encrypted: &[u8], code: &str) -> Result<Option<i64>, Error> {
        let seed = self.decrypt(&format!("users:totp_secret_enc:{id}"), encrypted)?;
        let otp = totp(seed, String::new())?;
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Crypto)?
            .as_secs();
        Ok(find_step(&otp, seconds, code))
    }
}

fn totp(raw: Vec<u8>, username: String) -> Result<TOTP, Error> {
    TOTP::new(
        TotpAlgorithm::SHA1,
        6,
        1,
        30,
        raw,
        Some("BGit".into()),
        username,
    )
    .map_err(|_| Error::Crypto)
}

fn find_step(otp: &TOTP, seconds: u64, code: &str) -> Option<i64> {
    let current = seconds / 30;
    let mut result = None;
    for step in current.saturating_sub(1)..=current + 1 {
        if bool::from(otp.generate(step * 30).as_bytes().ct_eq(code.as_bytes())) {
            result = Some(step as i64);
        }
    }
    result
}

pub struct Enrollment {
    pub uri: String,
    pub svg: String,
    pub encrypted: Vec<u8>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn hmac_vector() {
        // RFC 4231, test case 2.
        let mac = super::hmac_sha256(b"Jefe", b"what do ya want for nothing?").unwrap();
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
    use super::*;
    #[test]
    fn prefixed_tokens_are_typed_and_checksummed() {
        let a = prefixed_token("bgrt_").unwrap();
        let b = prefixed_token("bgrt_").unwrap();
        let (a, b) = (a.expose_secret(), b.expose_secret());
        assert_eq!(a.len(), 56);
        assert_ne!(a, b);
        let body = &a[5..48];
        assert!(body.bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_eq!(
            &a[48..],
            format!("{:08x}", crc32fast::hash(body.as_bytes()))
        );
        assert_eq!(prefixed_token("bgj_").unwrap().expose_secret().len(), 55);
        assert!(prefixed_token("xyz_").is_err());
    }
    #[test]
    fn column_seal_is_bound_to_its_row() {
        let key = MasterKey::generate().unwrap();
        let sealed = key
            .seal_column("ci_variables", "value_enc", 7, b"s3cret")
            .unwrap();
        assert_eq!(
            key.open_column("ci_variables", "value_enc", 7, &sealed)
                .unwrap(),
            b"s3cret"
        );
        assert!(
            key.open_column("ci_variables", "value_enc", 8, &sealed)
                .is_err()
        );
        assert!(
            key.open_column("ci_pipelines", "value_enc", 7, &sealed)
                .is_err()
        );
    }
    #[tokio::test]
    async fn password_policy_and_phc() {
        assert!(!permitted(&"a".repeat(11)));
        assert!(!permitted(&"a".repeat(129)));
        let pass = token().unwrap();
        let encoded = hash_password(pass.clone()).await.unwrap();
        assert!(
            encoded
                .expose_secret()
                .starts_with("$argon2id$v=19$m=65536,t=3,p=1$")
        );
        let verified = verify_password(pass, Some(encoded)).await.unwrap();
        assert!(verified.valid && verified.replacement.is_none());
        assert!(!verify_password(token().unwrap(), None).await.unwrap().valid);
    }
    #[test]
    fn encrypted_seeds_are_bound_to_owner_and_version() {
        let key = MasterKey::generate().unwrap();
        let seed = random::<20>().unwrap();
        let mut enc = key.encrypt("users:totp_secret_enc:1", &seed).unwrap();
        assert_eq!(key.decrypt("users:totp_secret_enc:1", &enc).unwrap(), seed);
        assert!(key.decrypt("users:totp_secret_enc:2", &enc).is_err());
        enc[0] = 2;
        assert!(key.decrypt("users:totp_secret_enc:1", &enc).is_err());
    }
    #[test]
    fn sealed_addresses_are_bound_to_their_job() {
        let key = MasterKey::generate().unwrap();
        let sealed = key.seal_previous_address(7, "old@example.test").unwrap();
        assert!(!sealed.contains("example"));
        assert_eq!(
            key.previous_address(7, &sealed).unwrap().expose_secret(),
            "old@example.test"
        );
        assert!(key.previous_address(8, &sealed).is_err());
        assert!(key.previous_address(7, "not base64!").is_err());
        let a = key.email_token("nonce").unwrap();
        assert_eq!(
            a.expose_secret(),
            key.email_token("nonce").unwrap().expose_secret()
        );
        assert_ne!(
            a.expose_secret(),
            key.reset_token("nonce").unwrap().expose_secret()
        );
    }
    #[test]
    fn unsubscribe_tokens_are_sealed_and_expire() {
        let key = MasterKey::generate().unwrap();
        let token = key.seal_unsubscribe(7, "issue", 42, 1000).unwrap();
        let text = token.expose_secret();
        let raw = URL_SAFE_NO_PAD.decode(text).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("issue"));
        let longest = key
            .seal_unsubscribe(i64::MAX, "issue", i64::MAX, i64::MAX)
            .unwrap();
        assert!(longest.expose_secret().len() <= 160);
        assert_eq!(
            key.open_unsubscribe(text, 999),
            Some(Unsubscribe {
                user_id: 7,
                target_type: "issue",
                target_id: 42
            })
        );
        // Expired, altered, foreign-key and other-purpose tokens are refused.
        assert_eq!(key.open_unsubscribe(text, 1000), None);
        let mut bytes = URL_SAFE_NO_PAD.decode(text).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert_eq!(
            key.open_unsubscribe(&URL_SAFE_NO_PAD.encode(bytes), 0),
            None
        );
        let other = MasterKey::generate().unwrap();
        assert_eq!(other.open_unsubscribe(text, 0), None);
        let sealed = key.seal_previous_address(7, "7:issue:42:1000").unwrap();
        assert_eq!(key.open_unsubscribe(&sealed, 0), None);
        assert_eq!(key.open_unsubscribe(&"A".repeat(161), 0), None);
        assert!(key.seal_unsubscribe(7, "project", 1, 1000).is_err());
        // Two tokens for the same payload differ (random nonce), both valid.
        let again = key.seal_unsubscribe(7, "issue", 42, 1000).unwrap();
        assert_ne!(again.expose_secret(), text);
        assert!(key.open_unsubscribe(again.expose_secret(), 0).is_some());
    }
    #[test]
    fn key_ring_opens_old_values_and_seals_with_the_current_key() {
        let old = MasterKey::generate().unwrap();
        let sealed = old
            .seal_column("webhooks", "secret_enc", 3, b"hook")
            .unwrap();
        let address = old.seal_previous_address(9, "a@example.test").unwrap();
        let link = old.seal_unsubscribe(1, "mr", 2, 100).unwrap();
        let derived = old.invite_token("n").unwrap();
        let new = MasterKey::generate().unwrap();
        assert!(
            new.open_column("webhooks", "secret_enc", 3, &sealed)
                .is_err()
        );
        let copy = MasterKey::from_bytes(*old.current.expose_secret());
        assert!(copy.same_key(&old) && !new.same_key(&old));
        let ring = new.with_previous(copy);
        assert_eq!(
            ring.open_column("webhooks", "secret_enc", 3, &sealed)
                .unwrap(),
            b"hook"
        );
        // Associated data still binds the value to its row under the previous key.
        assert!(
            ring.open_column("webhooks", "secret_enc", 4, &sealed)
                .is_err()
        );
        assert_eq!(
            ring.previous_address(9, &address).unwrap().expose_secret(),
            "a@example.test"
        );
        assert!(ring.open_unsubscribe(link.expose_secret(), 0).is_some());
        // New values and derived tokens use the current key only.
        let resealed = ring
            .seal_column("webhooks", "secret_enc", 3, b"hook")
            .unwrap();
        assert!(
            old.open_column("webhooks", "secret_enc", 3, &resealed)
                .is_err()
        );
        assert_ne!(
            ring.invite_token("n").unwrap().expose_secret(),
            derived.expose_secret()
        );
    }
    #[test]
    fn key_files_are_created_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        MasterKey::create_file(&path).unwrap();
        assert!(MasterKey::create_file(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap().len(), 32);
        let a = MasterKey::read_file(&path).unwrap();
        assert!(a.same_key(&MasterKey::read_file(&path).unwrap()));
        std::fs::write(dir.path().join("short"), [0u8; 31]).unwrap();
        assert!(MasterKey::read_file(&dir.path().join("short")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
    #[test]
    fn accepts_one_step_of_drift() {
        let otp = totp(random::<20>().unwrap().to_vec(), "alice".into()).unwrap();
        for step in [99, 100, 101] {
            assert_eq!(
                find_step(&otp, 3000, &otp.generate(step * 30)),
                Some(step as i64)
            );
        }
        assert_eq!(find_step(&otp, 3000, "invalid"), None);
    }
}
