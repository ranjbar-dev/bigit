//! Outbound network safety (SECURITY.md §4, "SSRF"). `addr`, `allow` and `target` are pure
//! rules; `client` (feature `net`) is `SafeClient`, the only outbound HTTP client.
pub mod addr;
pub mod allow;
#[cfg(feature = "net")]
pub mod client;
pub mod target;

pub use allow::Allowlist;
#[cfg(feature = "net")]
pub use client::SafeClient;

/// Operator-level allowlist entries from `BIGIT__OUTBOUND_ALLOWLIST` (for example the
/// Trivy sidecar), merged with the administrator's instance setting at use.
pub fn env_allowlist() -> Result<Allowlist, allow::InvalidEntry> {
    match std::env::var("BIGIT__OUTBOUND_ALLOWLIST") {
        Ok(text) => Allowlist::parse_list(&text),
        Err(_) => Ok(Allowlist::default()),
    }
}
