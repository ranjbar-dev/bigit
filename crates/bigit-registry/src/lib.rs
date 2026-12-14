#![forbid(unsafe_code)]
//! Container registry building blocks (docs/REGISTRY.md §1), free of HTTP and database
//! code so they can be tested in isolation:
//!
//! * [`name`]: repository names and tags (OCI grammar, BiGit project paths).
//! * [`digest`]: `sha256:<hex>` content digests (the only supported algorithm).
//! * [`error`]: OCI error codes and their JSON body.
//! * [`manifest`]: image manifest and index parsing, media types and validation.
//! * [`token`]: Docker token auth: scopes, ES256 JWTs, JWKS and RFC 7638 thumbprints.
//! * [`cosign`]: cosign public keys and simple-signing signature verification.
//! * [`trivy`]: the Trivy client invocation and JSON report parsing.
//! * [`cleanup`]: tag cleanup policy evaluation.
//! * [`packages`]: npm, cargo and generic package registries (protocol and validation).
//!
//! bigit-server serves the OCI distribution API on its registry listener and keeps the
//! metadata in Postgres; this crate never touches either.

pub mod cleanup;
pub mod cosign;
pub mod digest;
pub mod error;
pub mod manifest;
pub mod name;
pub mod packages;
pub mod token;
pub mod trivy;

pub use digest::Digest;
pub use error::{Code, OciError};
