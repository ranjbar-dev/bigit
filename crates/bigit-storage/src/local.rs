//! Local-disk backend.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::{
    ObjectReader, PutOptions, RegistryUploadId, Sha256Digest, Storage, StorageError, StorageKey,
    StoredObject, UploadSecret,
};

const TMP_DIR: &str = "tmp";
const TMP_SUFFIX: &str = ".part";
const CHUNK: usize = 64 * 1024;

/// Stores objects as files under a root directory (`/data` in production).
///
/// Writes go to `<root>/tmp/<random>.part` on the same file system, are hashed while
/// streaming, synced, and renamed into place, so readers never see partial objects.
#[derive(Debug, Clone)]
pub struct LocalDisk {
    root: PathBuf,
}

/// A temporary file that is removed unless it was renamed into place. Cancelled writes
/// (dropped futures) are cleaned up in the background.
struct TempFile {
    path: Option<PathBuf>,
}

impl TempFile {
    async fn remove(mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path).await;
        }
    }

    fn disarm(mut self) {
        self.path = None;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn_blocking(move || {
                        let _ = std::fs::remove_file(path);
                    });
                }
                Err(_) => {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
}

impl LocalDisk {
    /// Use `root` (an absolute path), creating it and its `tmp` directory if needed.
    pub async fn new(root: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(StorageError::InvalidRoot);
        }
        fs::create_dir_all(root.join(TMP_DIR)).await?;
        Ok(Self { root })
    }

    /// The file path of `key` (for diagnostics and tools such as `git` that need paths).
    pub fn path(&self, key: &StorageKey) -> PathBuf {
        let mut path = self.root.clone();
        for segment in key.segments() {
            path.push(segment);
        }
        path
    }

    /// Remove temporary files older than `max_age` left behind by crashes (or by a write
    /// cancelled while its file was being created). Returns how many were removed. Run
    /// from a periodic worker job with an age well above the longest upload, e.g. 24 h.
    pub async fn sweep_temp(&self, max_age: Duration) -> Result<usize, StorageError> {
        let cutoff = SystemTime::now()
            .checked_sub(max_age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut entries = fs::read_dir(self.root.join(TMP_DIR)).await?;
        let mut removed = 0;
        while let Some(entry) = entries.next_entry().await? {
            let is_part = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(TMP_SUFFIX));
            let metadata = entry.metadata().await?;
            if is_part && metadata.is_file() && metadata.modified()? < cutoff {
                match fs::remove_file(entry.path()).await {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(removed)
    }

    /// Stream `body` into a synced temporary file, enforcing the cap and hashing.
    async fn write_temp<R>(
        &self,
        mut body: R,
        options: PutOptions,
    ) -> Result<(TempFile, StoredObject), StorageError>
    where
        R: AsyncRead + Send + Unpin,
    {
        let name = format!("{}{TMP_SUFFIX}", uuid::Uuid::new_v4().simple());
        let path = self.root.join(TMP_DIR).join(name);
        // Armed before the file exists so a cancelled open is cleaned up as well. A file
        // created by an open that was cancelled mid-flight is left to `sweep_temp`.
        let temp = TempFile {
            path: Some(path.clone()),
        };
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await?;
        match stream_into(&mut body, &mut file, options).await {
            Ok(object) => {
                drop(file);
                Ok((temp, object))
            }
            Err(error) => {
                drop(file);
                temp.remove().await;
                Err(error)
            }
        }
    }

    /// Rename a finished temporary file to `dest`, creating parent directories.
    async fn publish(&self, temp: TempFile, dest: &Path) -> Result<(), StorageError> {
        let Some(source) = temp.path.clone() else {
            return Ok(());
        };
        if let Some(parent) = dest.parent()
            && let Err(e) = fs::create_dir_all(parent).await
        {
            temp.remove().await;
            return Err(e.into());
        }
        if let Err(e) = fs::rename(&source, dest).await {
            temp.remove().await;
            return Err(e.into());
        }
        temp.disarm();
        sync_dir(dest.parent()).await;
        Ok(())
    }
}

/// The result of [`LocalDisk::append`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    /// The object's size after the append.
    pub size: u64,
    /// SHA-256 of the appended bytes only.
    pub chunk_sha256: Sha256Digest,
}

/// An object taken away from its key by [`LocalDisk::seal`]: only its holder can read or
/// publish it. Dropping it removes the file.
pub struct Sealed {
    temp: TempFile,
    size: u64,
}

impl Sealed {
    /// The size when it was sealed.
    pub fn size(&self) -> u64 {
        self.size
    }
}

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealed").field("size", &self.size).finish()
    }
}

/// Resumable objects: registry blob uploads (`StorageKey::registry_upload`). These
/// operations are specific to the local disk; an object-store backend would use multipart
/// uploads instead.
impl LocalDisk {
    /// Create an empty object, failing if it already exists.
    pub async fn create_empty(&self, key: &StorageKey) -> Result<(), StorageError> {
        let path = self.path(key);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await?
            .sync_all()
            .await?;
        Ok(())
    }

    /// Write `body` at `offset` of an existing object, first discarding anything after
    /// `offset` (left by an interrupted earlier append). The object may not grow beyond
    /// `max_total` bytes; on any error it is truncated back to `offset`.
    pub async fn append<R>(
        &self,
        key: &StorageKey,
        offset: u64,
        mut body: R,
        max_total: u64,
    ) -> Result<Appended, StorageError>
    where
        R: AsyncRead + Send + Unpin,
    {
        use tokio::io::AsyncSeekExt;
        let mut file = OpenOptions::new().write(true).open(self.path(key)).await?;
        if file.metadata().await?.len() < offset {
            return Err(StorageError::Io(std::io::Error::new(
                ErrorKind::UnexpectedEof,
                "object is shorter than the offset",
            )));
        }
        file.set_len(offset).await?;
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        let mut hasher = Sha256::new();
        let mut size = offset;
        let mut buf = vec![0u8; CHUNK];
        let result: Result<(), StorageError> = async {
            loop {
                let n = body.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                size = size.saturating_add(n as u64);
                if size > max_total {
                    return Err(StorageError::TooLarge { limit: max_total });
                }
                hasher.update(&buf[..n]);
                file.write_all(&buf[..n]).await?;
            }
            file.flush().await?;
            file.sync_all().await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            let _ = file.set_len(offset).await;
            return Err(e);
        }
        Ok(Appended {
            size,
            chunk_sha256: Sha256Digest(hasher.finalize().into()),
        })
    }

    /// Size and SHA-256 of an object (read in full), or `None` if it does not exist.
    pub async fn digest(&self, key: &StorageKey) -> Result<Option<StoredObject>, StorageError> {
        let Some(mut object) = self.open(key).await? else {
            return Ok(None);
        };
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = object.reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            size += n as u64;
            hasher.update(&buf[..n]);
        }
        Ok(Some(StoredObject {
            size,
            sha256: Sha256Digest(hasher.finalize().into()),
        }))
    }

    /// Move a finished object to its content address `to`. If `to` already exists (same
    /// content) the source is removed and the existing object kept.
    pub async fn promote(&self, from: &StorageKey, to: &StorageKey) -> Result<(), StorageError> {
        let (source, dest) = (self.path(from), self.path(to));
        if fs::try_exists(&dest).await? {
            not_found_as(fs::remove_file(&source).await, ())?;
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).await?;
        }
        match fs::rename(&source, &dest).await {
            Ok(()) => {
                sync_dir(dest.parent()).await;
                Ok(())
            }
            Err(_) if fs::try_exists(&dest).await.unwrap_or(false) => {
                let _ = fs::remove_file(&source).await;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Take a finished object away from its key: it is renamed to a private temporary
    /// path, so a later request that opens the key (an append to the same upload) fails
    /// instead of changing the bytes about to be verified and published. `None` if the
    /// object does not exist. The caller must make sure no handle to the object is still
    /// writing (the registry's upload lease does); a rename does not stop an open handle.
    /// The sealed file is removed when the [`Sealed`] is dropped without being promoted
    /// (or by [`LocalDisk::sweep_temp`] after a crash).
    pub async fn seal(&self, key: &StorageKey) -> Result<Option<Sealed>, StorageError> {
        let source = self.path(key);
        let dest = self
            .root
            .join(TMP_DIR)
            .join(format!("{}{TMP_SUFFIX}", uuid::Uuid::new_v4().simple()));
        // Armed first so a cancelled rename is cleaned up as well.
        let temp = TempFile {
            path: Some(dest.clone()),
        };
        match fs::rename(&source, &dest).await {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {
                temp.disarm();
                return Ok(None);
            }
            Err(e) => {
                temp.disarm();
                return Err(e.into());
            }
        }
        let size = fs::metadata(&dest).await?.len();
        Ok(Some(Sealed { temp, size }))
    }

    /// SHA-256 of a sealed object (read in full).
    pub async fn sealed_digest(&self, sealed: &Sealed) -> Result<StoredObject, StorageError> {
        let path = sealed
            .temp
            .path
            .as_deref()
            .ok_or(StorageError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                "sealed object is gone",
            )))?;
        let mut file = File::open(path).await?;
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            size += n as u64;
            hasher.update(&buf[..n]);
        }
        Ok(StoredObject {
            size,
            sha256: Sha256Digest(hasher.finalize().into()),
        })
    }

    /// Move a sealed object to its content address `to`. If `to` already exists (same
    /// content) the sealed file is removed and the existing object kept.
    pub async fn promote_sealed(
        &self,
        sealed: Sealed,
        to: &StorageKey,
    ) -> Result<(), StorageError> {
        let dest = self.path(to);
        if fs::try_exists(&dest).await? {
            sealed.temp.remove().await;
            return Ok(());
        }
        match self.publish(sealed.temp, &dest).await {
            Ok(()) => Ok(()),
            // A concurrent writer of the same content won the race.
            Err(StorageError::Io(_)) if fs::try_exists(&dest).await.unwrap_or(false) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Registry upload objects last modified more than `max_age` ago.
    pub async fn stale_registry_uploads(
        &self,
        max_age: Duration,
    ) -> Result<Vec<RegistryUploadId>, StorageError> {
        self.stale_in(&["registry", "uploads"], max_age, RegistryUploadId::parse)
            .await
    }

    /// Registry blobs whose digest starts with the byte `shard`, last modified more than
    /// `max_age` ago.
    pub async fn stale_registry_blobs(
        &self,
        shard: u8,
        max_age: Duration,
    ) -> Result<Vec<Sha256Digest>, StorageError> {
        let shard = format!("{shard:02x}");
        self.stale_in(
            &["registry", "blobs", "sha256", &shard],
            max_age,
            Sha256Digest::from_hex,
        )
        .await
    }

    /// Package uploads (`StorageKey::package_upload`) last modified more than `max_age`
    /// ago: left behind by crashed or abandoned publishes.
    pub async fn stale_package_uploads(
        &self,
        max_age: Duration,
    ) -> Result<Vec<UploadSecret>, StorageError> {
        self.stale_in(&["packages", "uploads"], max_age, UploadSecret::parse)
            .await
    }

    async fn stale_in<T>(
        &self,
        dir: &[&str],
        max_age: Duration,
        parse: fn(&str) -> Option<T>,
    ) -> Result<Vec<T>, StorageError> {
        let cutoff = SystemTime::now()
            .checked_sub(max_age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut path = self.root.clone();
        for part in dir {
            path.push(part);
        }
        let mut entries = match fs::read_dir(&path).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let Some(id) = entry.file_name().to_str().and_then(parse) else {
                continue;
            };
            let metadata = entry.metadata().await?;
            if metadata.is_file() && metadata.modified()? < cutoff {
                out.push(id);
            }
        }
        Ok(out)
    }
}

async fn stream_into<R>(
    body: &mut R,
    file: &mut File,
    options: PutOptions,
) -> Result<StoredObject, StorageError>
where
    R: AsyncRead + Send + Unpin,
{
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = body.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        size = size.saturating_add(n as u64);
        if size > options.max_bytes {
            return Err(StorageError::TooLarge {
                limit: options.max_bytes,
            });
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).await?;
    }
    file.flush().await?;
    file.sync_all().await?;
    let sha256 = Sha256Digest(hasher.finalize().into());
    if options
        .expected_sha256
        .is_some_and(|expected| expected != sha256)
    {
        return Err(StorageError::DigestMismatch);
    }
    Ok(StoredObject { size, sha256 })
}

/// Make a rename durable by syncing the directory (Unix only; Windows has no directory
/// handles for this and NTFS journals metadata).
async fn sync_dir(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(dir) = dir {
        let dir = dir.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || std::fs::File::open(dir)?.sync_all()).await;
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn not_found_as<T>(result: std::io::Result<T>, missing: T) -> Result<T, StorageError> {
    match result {
        Ok(value) => Ok(value),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(missing),
        Err(e) => Err(e.into()),
    }
}

impl Storage for LocalDisk {
    type Reader = File;

    async fn put<R>(
        &self,
        key: &StorageKey,
        body: R,
        options: PutOptions,
    ) -> Result<StoredObject, StorageError>
    where
        R: AsyncRead + Send + Unpin,
    {
        let (temp, object) = self.write_temp(body, options).await?;
        self.publish(temp, &self.path(key)).await?;
        Ok(object)
    }

    async fn put_content_addressed<R, F>(
        &self,
        body: R,
        options: PutOptions,
        key_for: F,
    ) -> Result<(StorageKey, StoredObject), StorageError>
    where
        R: AsyncRead + Send + Unpin,
        F: FnOnce(&Sha256Digest) -> StorageKey + Send,
    {
        let (temp, object) = self.write_temp(body, options).await?;
        let key = key_for(&object.sha256);
        let dest = self.path(&key);
        if fs::try_exists(&dest).await? {
            temp.remove().await;
            return Ok((key, object));
        }
        match self.publish(temp, &dest).await {
            Ok(()) => Ok((key, object)),
            // A concurrent writer of the same content won the race (Windows refuses to
            // replace a file another handle has open); the stored bytes are identical.
            Err(StorageError::Io(_)) if fs::try_exists(&dest).await.unwrap_or(false) => {
                Ok((key, object))
            }
            Err(e) => Err(e),
        }
    }

    async fn open(&self, key: &StorageKey) -> Result<Option<ObjectReader<File>>, StorageError> {
        let Some(file) = not_found_as(File::open(self.path(key)).await.map(Some), None)? else {
            return Ok(None);
        };
        let metadata = file.metadata().await?;
        if !metadata.is_file() {
            return Ok(None);
        }
        Ok(Some(ObjectReader {
            reader: file,
            size: metadata.len(),
        }))
    }

    async fn exists(&self, key: &StorageKey) -> Result<bool, StorageError> {
        not_found_as(
            fs::metadata(self.path(key)).await.map(|m| m.is_file()),
            false,
        )
    }

    async fn delete(&self, key: &StorageKey) -> Result<bool, StorageError> {
        not_found_as(fs::remove_file(self.path(key)).await.map(|()| true), false)
    }
}
