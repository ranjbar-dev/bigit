//! Container registry (M5, docs/REGISTRY.md).
//!
//! * `oci`: the OCI distribution API on the registry listener (`BIGIT__REGISTRY__LISTEN`,
//!   behind `bigit-docker.nshub.net`): its own router with streaming bodies and no API
//!   time limit, never reachable through the web host's API router.
//! * `token`: Docker token auth at `/-/registry/token` and the JWKS.
//! * `api`: the registry pages of the UI, cleanup policies, settings and signing keys.
//! * `signing`: cosign verification against trusted keys.
//! * `tasks`: garbage collection, cleanup policies, scans and signature checks, run by the
//!   server (it owns the storage volume and the signing key).
use anyhow::Context;
use bigit_registry::token::{Issuer, Verifier};
use secrecy::SecretString;
use std::{future::Future, net::SocketAddr, pin::Pin, sync::Arc};

pub(crate) mod api;
pub(crate) mod oci;
pub(crate) mod signing;
pub(crate) mod tasks;
#[cfg(test)]
mod tests;
pub(crate) mod token;

/// Default cap of one blob (10 GiB).
const DEFAULT_MAX_BLOB: u64 = 10 * 1024 * 1024 * 1024;
/// Default registry storage quota of one project (50 GiB, like packages).
const DEFAULT_PROJECT_QUOTA: i64 = 50 * 1024 * 1024 * 1024;

/// A vulnerability scanner (the Trivy client in production).
pub(crate) trait Scanner: Send + Sync {
    /// Scan `image` (`<registry address>/<name>@<digest>`), pulling with `token`, and
    /// return Trivy's JSON report.
    fn scan<'a>(
        &'a self,
        image: &'a str,
        token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + 'a>>;
}

/// Registry configuration and keys, shared by the listener, the API and the tasks.
pub(crate) struct State {
    pub(crate) issuer: Issuer,
    pub(crate) verifier: Verifier,
    /// The registry host: the JWT audience and the `service` of the challenge.
    pub(crate) service: String,
    /// The web host: the JWT issuer.
    pub(crate) issuer_name: String,
    /// The token endpoint URL.
    pub(crate) realm: String,
    pub(crate) max_blob: u64,
    /// Bytes of distinct blobs one project may link (0 = unlimited), checked when an
    /// upload is finished or a blob is mounted.
    pub(crate) project_quota: i64,
    pub(crate) scanner: Option<Arc<dyn Scanner>>,
    /// How the scanner reaches the registry listener (`host:port`).
    pub(crate) scan_address: String,
    /// Wakes the maintenance task for an immediate GC run.
    pub(crate) gc_now: tokio::sync::Notify,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("service", &self.service)
            .field("kid", &self.issuer.kid())
            .finish()
    }
}

pub(crate) type Registry = Arc<State>;

impl State {
    /// A registry with the given signing key (and optionally a previous key that is still
    /// trusted while tokens signed with it expire).
    pub(crate) fn new(
        key_pem: &str,
        previous_pem: Option<&str>,
        service: String,
        origin: &str,
    ) -> anyhow::Result<Self> {
        let issuer = Issuer::from_pem(key_pem).context("invalid registry signing key")?;
        let mut keys = vec![issuer.verifying_key()];
        if let Some(pem) = previous_pem {
            keys.push(
                bigit_registry::token::public_from_private(pem)
                    .or_else(|_| bigit_registry::token::public_key(pem))
                    .context("invalid previous registry signing key")?,
            );
        }
        let issuer_name = origin
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(origin)
            .trim_end_matches('/')
            .to_owned();
        Ok(Self {
            verifier: Verifier::new(&keys, &issuer_name, &service),
            issuer,
            realm: format!("{}/-/registry/token", origin.trim_end_matches('/')),
            issuer_name,
            service,
            max_blob: DEFAULT_MAX_BLOB,
            project_quota: DEFAULT_PROJECT_QUOTA,
            scanner: None,
            scan_address: "localhost:5000".into(),
            gc_now: tokio::sync::Notify::new(),
        })
    }
}

fn read_secret(var: &str) -> anyhow::Result<Option<String>> {
    let Some(path) = std::env::var_os(var) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {var}"))?;
    Ok(Some(text))
}

/// Load the registry from the environment. `None` (registry off) without a signing key.
pub(crate) fn load() -> anyhow::Result<Option<(Registry, SocketAddr)>> {
    let Some(key) = read_secret("BIGIT__REGISTRY__JWT_KEY_FILE")? else {
        return Ok(None);
    };
    let previous = read_secret("BIGIT__REGISTRY__JWT_PREVIOUS_KEY_FILE")?;
    let mut state = State::new(
        &key,
        previous.as_deref(),
        crate::ci::registry_host(),
        &bigit_mail::origin(),
    )?;
    drop(key);
    let listen: SocketAddr = std::env::var("BIGIT__REGISTRY__LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:5000".into())
        .parse()
        .context("invalid BIGIT__REGISTRY__LISTEN")?;
    if let Ok(max) = std::env::var("BIGIT__REGISTRY__MAX_BLOB_BYTES") {
        state.max_blob = max
            .parse()
            .context("invalid BIGIT__REGISTRY__MAX_BLOB_BYTES")?;
    }
    if let Ok(quota) = std::env::var("BIGIT__REGISTRY__PROJECT_QUOTA_BYTES") {
        state.project_quota = quota
            .parse::<i64>()
            .ok()
            .filter(|q| *q >= 0)
            .context("invalid BIGIT__REGISTRY__PROJECT_QUOTA_BYTES")?;
    }
    state.scan_address = std::env::var("BIGIT__REGISTRY__SCAN_ADDRESS")
        .unwrap_or_else(|_| format!("localhost:{}", listen.port()));
    if let Ok(server) = std::env::var("BIGIT__TRIVY__SERVER") {
        let server = bigit_registry::trivy::validate_server(&server)
            .context("invalid BIGIT__TRIVY__SERVER")?
            .to_owned();
        let binary = std::env::var("BIGIT__TRIVY__BINARY").unwrap_or_else(|_| "trivy".into());
        state.scanner = Some(Arc::new(tasks::TrivyCli::new(binary, server)));
    }
    Ok(Some((Arc::new(state), listen)))
}

/// Registry routes on the API router: the token endpoint, the JWKS and the UI API.
pub(crate) fn register(app: axum::Router) -> axum::Router {
    let app = token::register(app);
    api::register(app)
}
