//! Storage keys: relative object paths built only from IDs and hashes.

use std::fmt;

use crate::StorageError;

/// A SHA-256 digest.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256Digest(pub [u8; 32]);

impl Sha256Digest {
    /// Lowercase hex (64 characters).
    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    /// Parse 64 hex characters (either case).
    pub fn from_hex(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        if bytes.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, [high, low]) in bytes.as_chunks::<2>().0.iter().enumerate() {
            out[i] = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Some(Self(out))
    }
}

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", self.to_hex())
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 0x0f)] as char);
    }
    out
}

/// The unguessable identifier of an upload: 128 bits rendered as 32 lowercase hex
/// characters. It appears in Markdown links (`/uploads/<secret>/<name>`) and in the
/// storage path, never the user's file name.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UploadSecret(String);

impl UploadSecret {
    /// A fresh random secret (UUID v4 from the OS CSPRNG, 122 random bits).
    pub fn generate() -> Self {
        Self(uuid::Uuid::new_v4().simple().to_string())
    }

    /// Accept exactly 32 lowercase hex characters (for example from a request path).
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(text.to_owned()))
    }

    /// The 32-character hex form.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UploadSecret {
    // The secret is a capability for the file; keep it out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UploadSecret(..)")
    }
}

/// The identifier of a registry upload session: 128 random bits as 32 lowercase hex
/// characters (the `<uuid>` of `/v2/<name>/blobs/uploads/<uuid>`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegistryUploadId([u8; 16]);

impl RegistryUploadId {
    /// A fresh random identifier (UUID v4 from the OS CSPRNG).
    pub fn generate() -> Self {
        Self(*uuid::Uuid::new_v4().as_bytes())
    }

    /// Accept exactly 32 lowercase hex characters.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 32
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, [high, low]) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
            out[i] = (nibble(*high)? << 4) | nibble(*low)?;
        }
        Some(Self(out))
    }

    /// The raw bytes (the database stores them as a `uuid`).
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// From the database `uuid` bytes.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for RegistryUploadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for RegistryUploadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegistryUploadId({})", hex(&self.0))
    }
}

/// Files kept per CI job (docs/ARCHITECTURE.md §11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactFile {
    /// `artifacts.zip`
    Archive,
    /// `metadata.json`
    Metadata,
}

/// Package formats; each has its own directory under `packages/` (docs/REGISTRY.md §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PackageStore {
    Npm,
    Cargo,
    Generic,
}

impl PackageStore {
    fn dir(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::Generic => "generic",
        }
    }
}

/// The relative location of an object inside a storage backend.
///
/// Keys can only be built by the constructors below from numeric IDs, upload secrets and
/// digests, so no user-controlled text ever reaches a path (AGENTS.md rule 7). The layout
/// follows docs/ARCHITECTURE.md §11.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct StorageKey(String);

fn positive(id: i64) -> Result<i64, StorageError> {
    if id > 0 {
        Ok(id)
    } else {
        Err(StorageError::InvalidKey)
    }
}

impl StorageKey {
    /// `uploads/<project_id>/<secret>` — a Markdown attachment of a project.
    pub fn upload(project_id: i64, secret: &UploadSecret) -> Result<Self, StorageError> {
        let project_id = positive(project_id)?;
        Ok(Self(format!("uploads/{project_id}/{}", secret.as_str())))
    }

    /// `lfs/sha256/<aa>/<bb>/<oid>` — a Git LFS object.
    pub fn lfs_object(oid: &Sha256Digest) -> Self {
        let hex = oid.to_hex();
        Self(format!("lfs/sha256/{}/{}/{hex}", &hex[..2], &hex[2..4]))
    }

    /// `registry/blobs/sha256/<aa>/<digest>` — an OCI registry blob.
    pub fn registry_blob(digest: &Sha256Digest) -> Self {
        let hex = digest.to_hex();
        Self(format!("registry/blobs/sha256/{}/{hex}", &hex[..2]))
    }

    /// `registry/uploads/<id>` — the data of an unfinished registry blob upload.
    pub fn registry_upload(id: &RegistryUploadId) -> Self {
        Self(format!("registry/uploads/{id}"))
    }

    /// `artifacts/<project_id>/<job_id>/artifacts.zip|metadata.json` — CI job artifacts.
    pub fn artifact(
        project_id: i64,
        job_id: i64,
        file: ArtifactFile,
    ) -> Result<Self, StorageError> {
        let (project_id, job_id) = (positive(project_id)?, positive(job_id)?);
        let name = match file {
            ArtifactFile::Archive => "artifacts.zip",
            ArtifactFile::Metadata => "metadata.json",
        };
        Ok(Self(format!("artifacts/{project_id}/{job_id}/{name}")))
    }

    /// `packages/<type>/<project_id>/sha256/<aa>/<hex>` — a package file, content-addressed
    /// within its project (identical files of one project share one object).
    pub fn package_file(
        store: PackageStore,
        project_id: i64,
        digest: &Sha256Digest,
    ) -> Result<Self, StorageError> {
        let project_id = positive(project_id)?;
        let hex = digest.to_hex();
        Ok(Self(format!(
            "packages/{}/{project_id}/sha256/{}/{hex}",
            store.dir(),
            &hex[..2]
        )))
    }

    /// `packages/uploads/<secret>` — a package file being received, before it is checked
    /// and moved to its content address.
    pub fn package_upload(id: &UploadSecret) -> Self {
        Self(format!("packages/uploads/{}", id.as_str()))
    }

    /// The relative path with `/` separators.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The key's path segments.
    pub(crate) fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

impl fmt::Debug for StorageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Upload keys contain the upload secret.
        match self.0.strip_prefix("uploads/") {
            Some(rest) => {
                let project = rest.split('/').next().unwrap_or_default();
                write!(f, "StorageKey(uploads/{project}/..)")
            }
            None => write!(f, "StorageKey({})", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let digest = Sha256Digest([0xab; 32]);
        let hex = "ab".repeat(32);
        assert_eq!(
            StorageKey::lfs_object(&digest).as_str(),
            format!("lfs/sha256/ab/ab/{hex}")
        );
        assert_eq!(
            StorageKey::registry_blob(&digest).as_str(),
            format!("registry/blobs/sha256/ab/{hex}")
        );
        let upload = RegistryUploadId::parse("00112233445566778899aabbccddeeff").unwrap();
        assert_eq!(
            StorageKey::registry_upload(&upload).as_str(),
            "registry/uploads/00112233445566778899aabbccddeeff"
        );
        assert_eq!(RegistryUploadId::from_bytes(*upload.as_bytes()), upload);
        for bad in ["../x", "00112233445566778899AABBCCDDEEFF", "0011"] {
            assert!(RegistryUploadId::parse(bad).is_none(), "{bad}");
        }
        assert!(RegistryUploadId::parse(&RegistryUploadId::generate().to_string()).is_some());
        assert_eq!(
            StorageKey::package_file(PackageStore::Cargo, 4, &digest)
                .unwrap()
                .as_str(),
            format!("packages/cargo/4/sha256/ab/{hex}")
        );
        assert!(StorageKey::package_file(PackageStore::Npm, 0, &digest).is_err());
        let staged = UploadSecret::parse("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(
            StorageKey::package_upload(&staged).as_str(),
            "packages/uploads/0123456789abcdef0123456789abcdef"
        );
        assert_eq!(
            StorageKey::artifact(3, 9, ArtifactFile::Metadata)
                .unwrap()
                .as_str(),
            "artifacts/3/9/metadata.json"
        );
        let secret = UploadSecret::parse("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(
            StorageKey::upload(7, &secret).unwrap().as_str(),
            "uploads/7/0123456789abcdef0123456789abcdef"
        );
        assert!(!format!("{:?}", StorageKey::upload(7, &secret).unwrap()).contains("0123"));
        assert!(!format!("{secret:?}").contains("0123"));
    }

    #[test]
    fn rejects_bad_ids_and_secrets() {
        let secret = UploadSecret::generate();
        assert_eq!(secret.as_str().len(), 32);
        assert!(UploadSecret::parse(secret.as_str()).is_some());
        assert!(StorageKey::upload(0, &secret).is_err());
        assert!(StorageKey::upload(-1, &secret).is_err());
        assert!(StorageKey::artifact(1, 0, ArtifactFile::Archive).is_err());
        for bad in [
            "../../etc/passwd",
            "0123456789ABCDEF0123456789ABCDEF",
            "abc",
            "0123456789abcdef0123456789abcde/",
        ] {
            assert!(UploadSecret::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn digest_hex_round_trip() {
        let digest = Sha256Digest(core::array::from_fn(|i| i as u8));
        assert_eq!(Sha256Digest::from_hex(&digest.to_hex()), Some(digest));
        assert_eq!(
            Sha256Digest::from_hex(&digest.to_hex().to_uppercase()),
            Some(digest)
        );
        assert_eq!(Sha256Digest::from_hex("zz"), None);
        assert_eq!(Sha256Digest::from_hex(&"g".repeat(64)), None);
    }
}
