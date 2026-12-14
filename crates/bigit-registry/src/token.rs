//! Docker token authentication (REGISTRY.md "Authentication"): requested scopes, ES256
//! JSON Web Tokens with an RFC 7638 `kid`, and the JWKS document.
//!
//! The JWS is produced and checked here with the ECDSA P-256 implementation of the
//! RustCrypto `p256` crate; nothing cryptographic is hand-written. Verification pins the
//! algorithm to ES256, accepts only keys BiGit configured (looked up by `kid`), and checks
//! issuer, audience, `exp`, `nbf` and a maximum lifetime.

use std::collections::BTreeSet;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p256::{
    SecretKey,
    ecdsa::{Signature, SigningKey, VerifyingKey, signature::Signer, signature::Verifier as _},
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Lifetime of tokens issued to clients (REGISTRY.md: `expires_in: 300`).
pub const TOKEN_SECONDS: i64 = 300;
/// Longest lifetime a verified token may claim (scanner tokens live longer than client
/// tokens because a scan may pull for several minutes).
pub const MAX_LIFETIME_SECONDS: i64 = 3600;
/// Allowed clock difference for `nbf`.
const LEEWAY: i64 = 30;
/// Longest accepted token.
const MAX_TOKEN_BYTES: usize = 16 * 1024;
/// Most `access` entries in one token.
pub const MAX_ACCESS_ENTRIES: usize = 16;

/// A registry action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    Pull,
    Push,
    Delete,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pull => "pull",
            Self::Push => "push",
            Self::Delete => "delete",
        }
    }
}

/// A requested `repository:<name>:<actions>` scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub name: String,
    pub actions: BTreeSet<Action>,
}

/// A malformed `scope` value, or too many scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid scope")]
pub struct InvalidScope;

/// Parse the `scope` query values. Several scopes may be given as separate parameters or
/// separated by spaces. Scopes of other types (e.g. `registry:catalog:*`) are ignored, as
/// are unknown actions; malformed repository scopes and too many scopes are errors.
pub fn parse_scopes<'a>(
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<Scope>, InvalidScope> {
    let mut out: Vec<Scope> = Vec::new();
    for value in values {
        for item in value.split(' ').filter(|s| !s.is_empty()) {
            if item.len() > 1024 {
                return Err(InvalidScope);
            }
            let (kind, rest) = item.split_once(':').ok_or(InvalidScope)?;
            let (name, actions) = rest.rsplit_once(':').ok_or(InvalidScope)?;
            if kind != "repository" {
                continue;
            }
            if name.is_empty() {
                return Err(InvalidScope);
            }
            let mut set = BTreeSet::new();
            for a in actions.split(',') {
                match a {
                    "pull" => {
                        set.insert(Action::Pull);
                    }
                    "push" => {
                        set.insert(Action::Push);
                    }
                    "delete" => {
                        set.insert(Action::Delete);
                    }
                    "*" => {
                        set.extend([Action::Pull, Action::Push, Action::Delete]);
                    }
                    _ => {}
                }
            }
            match out.iter_mut().find(|s| s.name == name) {
                Some(existing) => existing.actions.extend(set),
                None => out.push(Scope {
                    name: name.to_owned(),
                    actions: set,
                }),
            }
            if out.len() > MAX_ACCESS_ENTRIES {
                return Err(InvalidScope);
            }
        }
    }
    Ok(out)
}

/// One granted resource in the `access` claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub actions: Vec<String>,
    /// The project the name resolved to when the token was issued; the registry refuses
    /// the entry if the name now resolves to another project.
    #[serde(rename = "bigit_project_id")]
    pub project_id: i64,
}

impl Access {
    pub fn repository(name: &str, project_id: i64, actions: &BTreeSet<Action>) -> Self {
        Self {
            kind: "repository".into(),
            name: name.to_owned(),
            actions: actions.iter().map(|a| a.as_str().to_owned()).collect(),
            project_id,
        }
    }
}

/// BiGit-specific facts about the principal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    /// The user (or bot user of a deploy/project token).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<i64>,
    /// Set for `CI_JOB_TOKEN`: the job, so the registry can tell whether its pipeline is
    /// still running (the signed-image policy exempts it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<i64>,
    /// Set for the internal vulnerability scanner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scanner: bool,
}

/// The JWT claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,
    pub sub: String,
    pub aud: Audience,
    pub exp: i64,
    pub nbf: i64,
    pub iat: i64,
    pub jti: String,
    pub access: Vec<Access>,
    pub bigit: Principal,
}

/// `aud` as a string or an array of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn contains(&self, value: &str) -> bool {
        match self {
            Self::One(a) => a == value,
            Self::Many(list) => list.iter().any(|a| a == value),
        }
    }
}

impl Claims {
    /// Whether the token grants `action` on the repository `name` resolved to `project_id`.
    pub fn allows(&self, name: &str, project_id: i64, action: Action) -> bool {
        self.access.iter().any(|a| {
            a.kind == "repository"
                && a.name == name
                && a.project_id == project_id
                && a.actions.iter().any(|x| x == action.as_str())
        })
    }

    /// Whether the token names `name` at all (for choosing 401 over 404).
    pub fn mentions(&self, name: &str) -> bool {
        self.access.iter().any(|a| a.name == name)
    }
}

/// Why a key or token was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("invalid signing key")]
    Key,
    #[error("invalid token")]
    Invalid,
    #[error("token expired or not yet valid")]
    Expired,
}

/// A public key in JWK form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
    pub kid: String,
    #[serde(rename = "use")]
    pub usage: String,
    pub alg: String,
}

/// `{"keys":[…]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwks {
    pub keys: Vec<Jwk>,
}

fn coordinates(key: &VerifyingKey) -> (String, String) {
    let point = key.to_sec1_point(false);
    let bytes = point.as_bytes();
    // Uncompressed SEC1: 0x04 || x (32 bytes) || y (32 bytes).
    (B64.encode(&bytes[1..33]), B64.encode(&bytes[33..65]))
}

/// The RFC 7638 JWK thumbprint (SHA-256, base64url) of a P-256 public key.
pub fn thumbprint(key: &VerifyingKey) -> String {
    let (x, y) = coordinates(key);
    // Members in lexicographic order, no whitespace (RFC 7638 §3.2).
    let canonical = format!(r#"{{"crv":"P-256","kty":"EC","x":"{x}","y":"{y}"}}"#);
    B64.encode(Sha256::digest(canonical.as_bytes()))
}

fn jwk(key: &VerifyingKey) -> Jwk {
    let (x, y) = coordinates(key);
    Jwk {
        kty: "EC".into(),
        crv: "P-256".into(),
        x,
        y,
        kid: thumbprint(key),
        usage: "sig".into(),
        alg: "ES256".into(),
    }
}

/// Parse a P-256 private key from PKCS#8 (`PRIVATE KEY`) or SEC1 (`EC PRIVATE KEY`) PEM.
fn secret_key(pem: &str) -> Result<SecretKey, TokenError> {
    SecretKey::from_pkcs8_pem(pem)
        .or_else(|_| SecretKey::from_sec1_pem(pem))
        .map_err(|_| TokenError::Key)
}

/// Issues tokens with the current key.
pub struct Issuer {
    key: SigningKey,
    kid: String,
}

impl std::fmt::Debug for Issuer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issuer").field("kid", &self.kid).finish()
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    alg: String,
    typ: Option<String>,
    kid: Option<String>,
    crit: Option<serde_json::Value>,
}

impl Issuer {
    /// Load the signing key from PEM (`jwt_signing_key.pem`).
    pub fn from_pem(pem: &str) -> Result<Self, TokenError> {
        let key = SigningKey::from(&secret_key(pem)?);
        let kid = thumbprint(key.verifying_key());
        Ok(Self { key, kid })
    }

    /// The key id (RFC 7638 thumbprint).
    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// The public half.
    pub fn verifying_key(&self) -> VerifyingKey {
        *self.key.verifying_key()
    }

    /// Sign `claims` as a compact JWS.
    pub fn sign(&self, claims: &Claims) -> Result<String, TokenError> {
        let header = Header {
            alg: "ES256".into(),
            typ: Some("JWT".into()),
            kid: Some(self.kid.clone()),
            crit: None,
        };
        let mut header = serde_json::to_value(&header).map_err(|_| TokenError::Key)?;
        if let Some(map) = header.as_object_mut() {
            map.remove("crit");
        }
        let head = B64.encode(header.to_string());
        let body = B64.encode(serde_json::to_vec(claims).map_err(|_| TokenError::Key)?);
        let signing_input = format!("{head}.{body}");
        let signature: Signature = self.key.sign(signing_input.as_bytes());
        Ok(format!(
            "{signing_input}.{}",
            B64.encode(signature.to_bytes())
        ))
    }
}

/// Verifies tokens against the trusted keys (current and previous).
#[derive(Debug, Clone)]
pub struct Verifier {
    keys: Vec<(String, VerifyingKey)>,
    issuer: String,
    audience: String,
}

impl Verifier {
    pub fn new(keys: &[VerifyingKey], issuer: &str, audience: &str) -> Self {
        Self {
            keys: keys.iter().map(|k| (thumbprint(k), *k)).collect(),
            issuer: issuer.to_owned(),
            audience: audience.to_owned(),
        }
    }

    /// The JWKS document of the trusted keys.
    pub fn jwks(&self) -> Jwks {
        Jwks {
            keys: self.keys.iter().map(|(_, k)| jwk(k)).collect(),
        }
    }

    /// Verify a compact JWS at time `now` (Unix seconds) and return its claims.
    pub fn verify(&self, token: &str, now: i64) -> Result<Claims, TokenError> {
        if token.len() > MAX_TOKEN_BYTES {
            return Err(TokenError::Invalid);
        }
        let mut parts = token.split('.');
        let (Some(head), Some(body), Some(sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(TokenError::Invalid);
        };
        let header: Header =
            serde_json::from_slice(&B64.decode(head).map_err(|_| TokenError::Invalid)?)
                .map_err(|_| TokenError::Invalid)?;
        // The algorithm is pinned: no `none`, no HMAC, no other curve.
        if header.alg != "ES256" || header.crit.is_some() {
            return Err(TokenError::Invalid);
        }
        let kid = header.kid.ok_or(TokenError::Invalid)?;
        let key = self
            .keys
            .iter()
            .find(|(k, _)| *k == kid)
            .map(|(_, key)| key)
            .ok_or(TokenError::Invalid)?;
        let sig = B64.decode(sig).map_err(|_| TokenError::Invalid)?;
        let signature = Signature::from_slice(&sig).map_err(|_| TokenError::Invalid)?;
        key.verify(&token.as_bytes()[..head.len() + 1 + body.len()], &signature)
            .map_err(|_| TokenError::Invalid)?;
        let claims: Claims =
            serde_json::from_slice(&B64.decode(body).map_err(|_| TokenError::Invalid)?)
                .map_err(|_| TokenError::Invalid)?;
        if claims.iss != self.issuer || !claims.aud.contains(&self.audience) {
            return Err(TokenError::Invalid);
        }
        if claims.access.len() > MAX_ACCESS_ENTRIES {
            return Err(TokenError::Invalid);
        }
        if claims.exp <= now
            || claims.nbf > now + LEEWAY
            || claims.exp - claims.iat > MAX_LIFETIME_SECONDS
            || claims.exp <= claims.iat
        {
            return Err(TokenError::Expired);
        }
        Ok(claims)
    }
}

/// Parse a PEM public key (SPKI) for the verifier, e.g. a previous signing key's public
/// half kept during rotation.
pub fn public_key(pem: &str) -> Result<VerifyingKey, TokenError> {
    VerifyingKey::from_public_key_pem(pem).map_err(|_| TokenError::Key)
}

/// The SPKI PEM of a verifying key.
pub fn public_pem(key: &VerifyingKey) -> Result<String, TokenError> {
    key.to_public_key_pem(p256::pkcs8::LineEnding::LF)
        .map_err(|_| TokenError::Key)
}

/// Parse the public key from a private key PEM (to trust a previous key during rotation).
pub fn public_from_private(pem: &str) -> Result<VerifyingKey, TokenError> {
    Ok(*SigningKey::from(&secret_key(pem)?).verifying_key())
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::{elliptic_curve::Generate, pkcs8::EncodePrivateKey};

    fn key() -> String {
        SecretKey::generate()
            .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string()
    }

    fn claims(now: i64) -> Claims {
        Claims {
            iss: "bigit.test".into(),
            sub: "alice".into(),
            aud: Audience::One("registry.test".into()),
            exp: now + 300,
            nbf: now,
            iat: now,
            jti: "j1".into(),
            access: vec![Access::repository(
                "team/api",
                7,
                &[Action::Pull, Action::Push].into(),
            )],
            bigit: Principal {
                user_id: Some(1),
                ..Default::default()
            },
        }
    }

    #[test]
    fn scopes() {
        let s = parse_scopes([
            "repository:team/api:pull,push",
            "repository:team/api:delete registry:catalog:*",
        ])
        .unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(
            s[0].actions,
            [Action::Pull, Action::Push, Action::Delete].into()
        );
        let s = parse_scopes(["repository:a/b:*"]).unwrap();
        assert_eq!(s[0].actions.len(), 3);
        assert!(parse_scopes(["repository"]).is_err());
        assert!(parse_scopes(["repository::pull"]).is_err());
        let many: Vec<String> = (0..20).map(|i| format!("repository:a/b{i}:pull")).collect();
        assert!(parse_scopes(many.iter().map(String::as_str)).is_err());
        assert!(
            parse_scopes(["repository:a/b:bogus"]).unwrap()[0]
                .actions
                .is_empty()
        );
    }

    #[test]
    fn round_trip_and_rejections() {
        let issuer = Issuer::from_pem(&key()).unwrap();
        let verifier = Verifier::new(&[issuer.verifying_key()], "bigit.test", "registry.test");
        let now = 1_800_000_000;
        let token = issuer.sign(&claims(now)).unwrap();
        let c = verifier.verify(&token, now + 1).unwrap();
        assert!(c.allows("team/api", 7, Action::Push));
        assert!(!c.allows("team/api", 8, Action::Push));
        assert!(!c.allows("team/api", 7, Action::Delete));
        assert!(!c.allows("team/other", 7, Action::Pull));
        // Expired, not yet valid.
        assert_eq!(verifier.verify(&token, now + 300), Err(TokenError::Expired));
        let mut early = claims(now);
        early.nbf = now + 100;
        assert_eq!(
            verifier.verify(&issuer.sign(&early).unwrap(), now),
            Err(TokenError::Expired)
        );
        let mut long = claims(now);
        long.exp = now + MAX_LIFETIME_SECONDS + 1;
        assert!(verifier.verify(&issuer.sign(&long).unwrap(), now).is_err());
        // Wrong issuer or audience.
        for v in [
            Verifier::new(&[issuer.verifying_key()], "other", "registry.test"),
            Verifier::new(&[issuer.verifying_key()], "bigit.test", "other"),
        ] {
            assert_eq!(v.verify(&token, now), Err(TokenError::Invalid));
        }
        // Another key with the same kid layout is unknown.
        let other = Issuer::from_pem(&key()).unwrap();
        assert_eq!(
            verifier.verify(&other.sign(&claims(now)).unwrap(), now),
            Err(TokenError::Invalid)
        );
        // Forged: claims changed after signing.
        let parts: Vec<&str> = token.split('.').collect();
        let mut forged_claims = claims(now);
        forged_claims.access[0].actions.push("delete".into());
        let forged = format!(
            "{}.{}.{}",
            parts[0],
            B64.encode(serde_json::to_vec(&forged_claims).unwrap()),
            parts[2]
        );
        assert_eq!(verifier.verify(&forged, now), Err(TokenError::Invalid));
        // alg=none and HS256 with the same kid.
        for alg in ["none", "HS256", "ES384", "es256"] {
            let head = B64.encode(format!(
                r#"{{"alg":"{alg}","typ":"JWT","kid":"{}"}}"#,
                issuer.kid()
            ));
            let t = format!("{head}.{}.{}", parts[1], parts[2]);
            assert_eq!(verifier.verify(&t, now), Err(TokenError::Invalid), "{alg}");
            let t = format!("{head}.{}.", parts[1]);
            assert_eq!(verifier.verify(&t, now), Err(TokenError::Invalid), "{alg}");
        }
        // Missing kid, extra segments, garbage.
        let head = B64.encode(r#"{"alg":"ES256"}"#);
        assert!(
            verifier
                .verify(&format!("{head}.{}.{}", parts[1], parts[2]), now)
                .is_err()
        );
        assert!(verifier.verify(&format!("{token}.x"), now).is_err());
        assert!(verifier.verify("a.b.c", now).is_err());
        assert!(verifier.verify(&"a".repeat(20000), now).is_err());
    }

    #[test]
    fn rotation_and_jwks() {
        let old = Issuer::from_pem(&key()).unwrap();
        let new = Issuer::from_pem(&key()).unwrap();
        let verifier = Verifier::new(
            &[new.verifying_key(), old.verifying_key()],
            "bigit.test",
            "registry.test",
        );
        let now = 1_800_000_000;
        assert!(
            verifier
                .verify(&old.sign(&claims(now)).unwrap(), now)
                .is_ok()
        );
        assert!(
            verifier
                .verify(&new.sign(&claims(now)).unwrap(), now)
                .is_ok()
        );
        let jwks = verifier.jwks();
        assert_eq!(jwks.keys.len(), 2);
        assert_eq!(jwks.keys[0].kid, new.kid());
        assert_eq!(jwks.keys[0].alg, "ES256");
        // PEM round trip of the public key keeps the thumbprint.
        let pem = public_pem(&new.verifying_key()).unwrap();
        assert_eq!(thumbprint(&public_key(&pem).unwrap()), new.kid());
        assert!(Issuer::from_pem("not a key").is_err());
    }

    #[test]
    fn rfc7638_example_shape() {
        // The thumbprint is the base64url SHA-256 of the canonical JWK members.
        let issuer = Issuer::from_pem(&key()).unwrap();
        let jwk = jwk(&issuer.verifying_key());
        let canonical = format!(
            r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
            jwk.x, jwk.y
        );
        assert_eq!(B64.encode(Sha256::digest(canonical)), jwk.kid);
        assert_eq!(jwk.kid.len(), 43);
        assert_eq!(B64.decode(&jwk.x).unwrap().len(), 32);
    }
}
