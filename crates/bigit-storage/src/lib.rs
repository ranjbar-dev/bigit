#![forbid(unsafe_code)]
//! Object storage for BiGit (uploads now; LFS objects, CI artifacts and registry blobs can
//! reuse it).
//!
//! * [`StorageKey`] — object locations built only from IDs and digests.
//! * [`Storage`] — the backend trait; [`LocalDisk`] stores under `/data` (an S3 backend can
//!   be added later without touching callers, docs/ARCHITECTURE.md §11).
//! * [`upload`] — upload helpers: display-name sanitising, magic-byte sniffing, the
//!   inline-vs-attachment decision and the response headers to send.
//!
//! # How the server uses this crate (uploads)
//!
//! 1. Stream the request body into [`Storage::put`] under
//!    `StorageKey::upload(project_id, &UploadSecret::generate())` with a byte cap.
//!    Nothing is visible at the key until the whole body was written, hashed and synced.
//! 2. Read the first [`upload::SNIFF_LEN`] bytes back (or keep them from the stream) and
//!    call [`upload::sniff`]; store the [`upload::ContentKind`], size, SHA-256 and
//!    [`upload::sanitize_file_name`] of the client's name in the database.
//! 3. Return [`upload::markdown_link`] to the editor.
//! 4. When serving, authorise the project first (hidden → 404), then send
//!    [`upload::serve_headers`] and stream [`Storage::open`].

mod key;
mod local;
pub mod upload;

use std::future::Future;

use tokio::io::AsyncRead;

pub use key::{
    ArtifactFile, PackageStore, RegistryUploadId, Sha256Digest, StorageKey, UploadSecret,
};
pub use local::{Appended, LocalDisk, Sealed};

/// Why a storage operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The body is larger than the cap passed to the write; nothing was stored.
    #[error("object exceeds the limit of {limit} bytes")]
    TooLarge {
        /// The cap in bytes.
        limit: u64,
    },
    /// The body's SHA-256 differs from the expected digest; nothing was stored.
    #[error("object digest does not match the expected digest")]
    DigestMismatch,
    /// A key could not be built (non-positive ID).
    #[error("invalid storage key")]
    InvalidKey,
    /// The storage root is not an absolute directory path.
    #[error("storage root must be an absolute path")]
    InvalidRoot,
    /// The underlying I/O failed.
    #[error("storage I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Limits and checks for a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PutOptions {
    /// Largest accepted body in bytes. Larger bodies fail with
    /// [`StorageError::TooLarge`] as soon as the cap is crossed.
    pub max_bytes: u64,
    /// Reject the body unless its SHA-256 equals this (LFS and registry uploads).
    pub expected_sha256: Option<Sha256Digest>,
}

impl PutOptions {
    /// Only a size cap.
    pub fn max_bytes(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            expected_sha256: None,
        }
    }
}

/// What was stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredObject {
    /// Size in bytes.
    pub size: u64,
    /// SHA-256 of the content, computed while streaming.
    pub sha256: Sha256Digest,
}

/// A readable object and its size.
#[derive(Debug)]
pub struct ObjectReader<R> {
    /// The content stream.
    pub reader: R,
    /// Size in bytes (for `Content-Length`).
    pub size: u64,
}

/// A storage backend. All methods are async and never block the runtime.
pub trait Storage: Send + Sync {
    /// Stream returned by [`Storage::open`].
    type Reader: AsyncRead + Send + Unpin + 'static;

    /// Stream `body` to `key`, replacing any existing object atomically. On any error
    /// (including the cap or digest check) nothing is visible at `key` and any previous
    /// object is untouched.
    fn put<R>(
        &self,
        key: &StorageKey,
        body: R,
        options: PutOptions,
    ) -> impl Future<Output = Result<StoredObject, StorageError>> + Send
    where
        R: AsyncRead + Send + Unpin;

    /// Stream `body` and store it under the key `key_for` derives from its SHA-256
    /// (content addressing, e.g. [`StorageKey::lfs_object`]). If an object already exists
    /// there it is kept and the new copy is discarded.
    fn put_content_addressed<R, F>(
        &self,
        body: R,
        options: PutOptions,
        key_for: F,
    ) -> impl Future<Output = Result<(StorageKey, StoredObject), StorageError>> + Send
    where
        R: AsyncRead + Send + Unpin,
        F: FnOnce(&Sha256Digest) -> StorageKey + Send;

    /// Open an object for streaming, or `None` if it does not exist.
    fn open(
        &self,
        key: &StorageKey,
    ) -> impl Future<Output = Result<Option<ObjectReader<Self::Reader>>, StorageError>> + Send;

    /// Whether an object exists.
    fn exists(&self, key: &StorageKey) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Delete an object; returns whether it existed.
    fn delete(&self, key: &StorageKey) -> impl Future<Output = Result<bool, StorageError>> + Send;
}
