//! LocalDisk against a temporary directory.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bigit_storage::{
    LocalDisk, PutOptions, Sha256Digest, Storage, StorageError, StorageKey, UploadSecret,
};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

async fn disk() -> (tempfile::TempDir, LocalDisk) {
    let dir = tempfile::tempdir().unwrap();
    let disk = LocalDisk::new(dir.path()).await.unwrap();
    (dir, disk)
}

fn upload_key(project: i64) -> StorageKey {
    StorageKey::upload(project, &UploadSecret::generate()).unwrap()
}

async fn read_all(disk: &LocalDisk, key: &StorageKey) -> Option<Vec<u8>> {
    let mut object = disk.open(key).await.unwrap()?;
    let mut out = Vec::new();
    object.reader.read_to_end(&mut out).await.unwrap();
    assert_eq!(out.len() as u64, object.size);
    Some(out)
}

fn temp_files(root: &Path) -> usize {
    std::fs::read_dir(root.join("tmp")).unwrap().count()
}

/// Yields `prefix`, then fails.
struct FailingReader {
    prefix: Option<&'static [u8]>,
}

impl AsyncRead for FailingReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.prefix.take() {
            Some(prefix) => {
                buf.put_slice(prefix);
                Poll::Ready(Ok(()))
            }
            None => Poll::Ready(Err(io::Error::other("connection reset"))),
        }
    }
}

/// Yields `prefix`, then never completes.
struct StalledReader {
    prefix: Option<&'static [u8]>,
}

impl AsyncRead for StalledReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.prefix.take() {
            Some(prefix) => {
                buf.put_slice(prefix);
                Poll::Ready(Ok(()))
            }
            None => Poll::Pending,
        }
    }
}

#[tokio::test]
async fn round_trip_with_hash() {
    let (_dir, disk) = disk().await;
    let key = upload_key(1);
    let stored = disk
        .put(&key, &b"abc"[..], PutOptions::max_bytes(10))
        .await
        .unwrap();
    assert_eq!(stored.size, 3);
    assert_eq!(stored.sha256.to_hex(), ABC_SHA256);
    assert_eq!(read_all(&disk, &key).await.unwrap(), b"abc");
    assert!(disk.exists(&key).await.unwrap());
    assert!(disk.delete(&key).await.unwrap());
    assert!(!disk.delete(&key).await.unwrap());
    assert!(!disk.exists(&key).await.unwrap());
    assert!(disk.open(&key).await.unwrap().is_none());
}

#[tokio::test]
async fn large_bodies_stream_and_hash() {
    let (_dir, disk) = disk().await;
    let body: Vec<u8> = (0..1_000_003u32).map(|i| (i % 251) as u8).collect();
    let key = upload_key(2);
    let stored = disk
        .put(&key, &body[..], PutOptions::max_bytes(body.len() as u64))
        .await
        .unwrap();
    assert_eq!(stored.size, body.len() as u64);
    use sha2_check::digest;
    assert_eq!(stored.sha256, digest(&body));
    assert_eq!(read_all(&disk, &key).await.unwrap(), body);
}

/// Independent SHA-256 of a buffer through the same audited crate, used as the oracle.
mod sha2_check {
    use bigit_storage::Sha256Digest;

    pub fn digest(bytes: &[u8]) -> Sha256Digest {
        use sha2::Digest;
        Sha256Digest(sha2::Sha256::digest(bytes).into())
    }
}

#[tokio::test]
async fn size_cap_is_enforced_without_leaving_files() {
    let (dir, disk) = disk().await;
    let key = upload_key(1);
    assert!(
        disk.put(&key, &b"0123456789"[..], PutOptions::max_bytes(10))
            .await
            .is_ok()
    );
    let err = disk
        .put(&key, &b"0123456789a"[..], PutOptions::max_bytes(10))
        .await
        .unwrap_err();
    assert!(matches!(err, StorageError::TooLarge { limit: 10 }), "{err}");
    // The previous object is untouched and no temporary file remains.
    assert_eq!(read_all(&disk, &key).await.unwrap(), b"0123456789");
    assert_eq!(temp_files(dir.path()), 0);

    let fresh = upload_key(1);
    assert!(
        disk.put(&fresh, &b"xx"[..], PutOptions::max_bytes(1))
            .await
            .is_err()
    );
    assert!(!disk.exists(&fresh).await.unwrap());
}

#[tokio::test]
async fn digest_mismatch_stores_nothing() {
    let (dir, disk) = disk().await;
    let key = upload_key(1);
    let options = PutOptions {
        max_bytes: 100,
        expected_sha256: Some(Sha256Digest::from_hex(ABC_SHA256).unwrap()),
    };
    assert!(matches!(
        disk.put(&key, &b"abd"[..], options).await,
        Err(StorageError::DigestMismatch)
    ));
    assert!(!disk.exists(&key).await.unwrap());
    assert_eq!(temp_files(dir.path()), 0);
    assert!(disk.put(&key, &b"abc"[..], options).await.is_ok());
}

#[tokio::test]
async fn failed_stream_leaves_no_partial_object() {
    let (dir, disk) = disk().await;
    let key = upload_key(1);
    let err = disk
        .put(
            &key,
            FailingReader {
                prefix: Some(b"partial"),
            },
            PutOptions::max_bytes(100),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StorageError::Io(_)));
    assert!(!disk.exists(&key).await.unwrap());
    assert!(!disk.path(&key).exists());
    assert_eq!(temp_files(dir.path()), 0);
}

async fn wait_for_temp_files(root: &Path, expected: usize) {
    for _ in 0..400 {
        if temp_files(root) == expected {
            return;
        }
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(temp_files(root), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_write_is_cleaned_up() {
    let (dir, disk) = disk().await;
    let key = upload_key(1);
    let task = {
        let (disk, key) = (disk.clone(), key.clone());
        tokio::spawn(async move {
            disk.put(
                &key,
                StalledReader {
                    prefix: Some(b"partial"),
                },
                PutOptions::max_bytes(100),
            )
            .await
        })
    };
    // The write is in progress: its temporary file exists, the object does not.
    wait_for_temp_files(dir.path(), 1).await;
    assert!(!disk.exists(&key).await.unwrap());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    wait_for_temp_files(dir.path(), 0).await;
    assert!(!disk.exists(&key).await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_content_addressed_uploads() {
    let (dir, disk) = disk().await;
    let body: Vec<u8> = (0..300_000u32).map(|i| (i % 13) as u8).collect();
    let mut tasks = Vec::new();
    for _ in 0..16 {
        let disk = disk.clone();
        let body = body.clone();
        tasks.push(tokio::spawn(async move {
            disk.put_content_addressed(
                &body[..],
                PutOptions::max_bytes(1 << 20),
                StorageKey::lfs_object,
            )
            .await
        }));
    }
    let mut keys = Vec::new();
    for task in tasks {
        let (key, stored) = task.await.unwrap().unwrap();
        assert_eq!(stored.sha256, sha2_check::digest(&body));
        keys.push(key);
    }
    keys.dedup();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0], StorageKey::lfs_object(&sha2_check::digest(&body)));
    assert_eq!(read_all(&disk, &keys[0]).await.unwrap(), body);
    assert_eq!(temp_files(dir.path()), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writes_to_one_key_never_mix() {
    let (_dir, disk) = disk().await;
    let key = upload_key(9);
    let bodies: Vec<Vec<u8>> = (0..8u8).map(|i| vec![i; 200_000]).collect();
    let mut tasks = Vec::new();
    for body in bodies.clone() {
        let disk = disk.clone();
        let key = key.clone();
        tasks.push(tokio::spawn(async move {
            disk.put(&key, &body[..], PutOptions::max_bytes(1 << 20))
                .await
        }));
    }
    for task in tasks {
        // On Windows a rename can lose to a concurrent one with an I/O error; that is a
        // failed write, never a mixed file.
        let _ = task.await.unwrap();
    }
    let stored = read_all(&disk, &key).await.unwrap();
    assert!(bodies.contains(&stored), "object mixes several writes");
}

#[tokio::test]
async fn keys_stay_inside_the_root() {
    let (dir, disk) = disk().await;
    let secret = UploadSecret::generate();
    let digest = Sha256Digest([7; 32]);
    for key in [
        StorageKey::upload(42, &secret).unwrap(),
        StorageKey::lfs_object(&digest),
        StorageKey::registry_blob(&digest),
        StorageKey::artifact(1, 2, bigit_storage::ArtifactFile::Archive).unwrap(),
    ] {
        let path = disk.path(&key);
        let relative = path.strip_prefix(dir.path()).expect("inside the root");
        assert!(
            relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "{relative:?}"
        );
    }
    // Hostile secrets can never be turned into keys.
    for hostile in [
        "../../../etc/passwd",
        "..",
        "a/b",
        "0123456789abcdef0123456789abcde\0",
    ] {
        assert!(UploadSecret::parse(hostile).is_none());
    }
    assert!(matches!(
        LocalDisk::new("relative/root").await,
        Err(StorageError::InvalidRoot)
    ));
}

#[tokio::test]
async fn sweep_removes_stale_temp_files() {
    let (dir, disk) = disk().await;
    std::fs::write(dir.path().join("tmp").join("stale.part"), b"x").unwrap();
    std::fs::write(dir.path().join("tmp").join("keep.txt"), b"x").unwrap();
    assert_eq!(disk.sweep_temp(Duration::from_secs(3600)).await.unwrap(), 0);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(disk.sweep_temp(Duration::from_millis(1)).await.unwrap(), 1);
    assert_eq!(temp_files(dir.path()), 1);
}

#[tokio::test]
async fn resumable_registry_uploads() {
    use bigit_storage::RegistryUploadId;
    let (dir, disk) = disk().await;
    let id = RegistryUploadId::generate();
    let key = StorageKey::registry_upload(&id);
    disk.create_empty(&key).await.unwrap();
    assert!(disk.create_empty(&key).await.is_err());
    let first = disk.append(&key, 0, &b"ab"[..], 10).await.unwrap();
    assert_eq!(first.size, 2);
    // A failed append leaves the object at its previous size.
    let failed = disk
        .append(
            &key,
            2,
            FailingReader {
                prefix: Some(b"zz"),
            },
            10,
        )
        .await;
    assert!(failed.is_err());
    assert_eq!(read_all(&disk, &key).await.unwrap(), b"ab");
    // Bytes past the offset (an interrupted append) are discarded.
    let second = disk.append(&key, 2, &b"c"[..], 10).await.unwrap();
    assert_eq!(second.size, 3);
    assert!(matches!(
        disk.append(&key, 3, &b"0123456789"[..], 10).await,
        Err(StorageError::TooLarge { limit: 10 })
    ));
    assert!(disk.append(&key, 9, &b"x"[..], 10).await.is_err());
    let whole = disk.digest(&key).await.unwrap().unwrap();
    assert_eq!(
        (whole.size, whole.sha256.to_hex().as_str()),
        (3, ABC_SHA256)
    );
    let blob = StorageKey::registry_blob(&whole.sha256);
    disk.promote(&key, &blob).await.unwrap();
    assert_eq!(read_all(&disk, &blob).await.unwrap(), b"abc");
    assert!(!disk.exists(&key).await.unwrap());
    // Promoting a duplicate keeps the stored object and drops the upload.
    let again = StorageKey::registry_upload(&RegistryUploadId::generate());
    disk.create_empty(&again).await.unwrap();
    disk.append(&again, 0, &b"abc"[..], 10).await.unwrap();
    disk.promote(&again, &blob).await.unwrap();
    assert!(!disk.exists(&again).await.unwrap());
    // Stale uploads are listed by age.
    let stale = StorageKey::registry_upload(&id);
    disk.create_empty(&stale).await.unwrap();
    assert!(
        disk.stale_registry_uploads(Duration::from_secs(3600))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        disk.stale_registry_uploads(Duration::ZERO).await.unwrap(),
        vec![id]
    );
    drop(dir);
}

/// REG-2: once an upload is sealed for verification, no request can append to it, so the
/// bytes that are hashed are exactly the bytes that are published.
#[tokio::test]
async fn sealed_uploads_cannot_change() {
    use bigit_storage::RegistryUploadId;
    let (dir, disk) = disk().await;
    let key = StorageKey::registry_upload(&RegistryUploadId::generate());
    disk.create_empty(&key).await.unwrap();
    disk.append(&key, 0, &b"abc"[..], 10).await.unwrap();
    let sealed = disk.seal(&key).await.unwrap().unwrap();
    assert_eq!(sealed.size(), 3);
    // The upload is gone from its key: a late append (or a second seal) finds nothing.
    assert!(disk.append(&key, 3, &b"evil"[..], 10).await.is_err());
    assert!(!disk.exists(&key).await.unwrap());
    assert!(disk.seal(&key).await.unwrap().is_none());
    let whole = disk.sealed_digest(&sealed).await.unwrap();
    assert_eq!(
        (whole.size, whole.sha256.to_hex().as_str()),
        (3, ABC_SHA256)
    );
    let blob = StorageKey::registry_blob(&whole.sha256);
    disk.promote_sealed(sealed, &blob).await.unwrap();
    assert_eq!(read_all(&disk, &blob).await.unwrap(), b"abc");
    assert_eq!(temp_files(dir.path()), 0);
    // A sealed upload that is not promoted (digest mismatch) is removed when dropped.
    let other = StorageKey::registry_upload(&RegistryUploadId::generate());
    disk.create_empty(&other).await.unwrap();
    disk.append(&other, 0, &b"xyz"[..], 10).await.unwrap();
    let sealed = disk.seal(&other).await.unwrap().unwrap();
    assert_eq!(temp_files(dir.path()), 1);
    drop(sealed);
    tokio::task::yield_now().await;
    for _ in 0..100 {
        if temp_files(dir.path()) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        tokio::task::yield_now().await;
    }
    assert_eq!(temp_files(dir.path()), 0);
    // Promoting a duplicate keeps the stored object and drops the sealed copy.
    let dup = StorageKey::registry_upload(&RegistryUploadId::generate());
    disk.create_empty(&dup).await.unwrap();
    disk.append(&dup, 0, &b"abc"[..], 10).await.unwrap();
    let sealed = disk.seal(&dup).await.unwrap().unwrap();
    disk.promote_sealed(sealed, &blob).await.unwrap();
    assert_eq!(read_all(&disk, &blob).await.unwrap(), b"abc");
    assert_eq!(temp_files(dir.path()), 0);
    drop(dir);
}
