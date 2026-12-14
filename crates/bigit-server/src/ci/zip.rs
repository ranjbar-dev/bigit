//! Reading artifact zip archives: the central directory for listings and validation, and
//! single entries streamed to the client.
//!
//! Listings never decompress anything, so a zip bomb costs nothing there: sizes are
//! reported, never inflated. Every entry name is checked for path traversal (zip-slip):
//! absolute paths, `..` and `.` segments, backslashes, drive letters and control
//! characters make the archive invalid. The directory size is capped and at most
//! [`MAX_ENTRIES`] entries are indexed (all are validated).
//!
//! ZIP64 is read (the runner's writer switches to it past 65 535 entries; the 1 GiB
//! artifact cap rules out the 4 GiB case): the ZIP64 end-of-central-directory record and
//! the ZIP64 extra field of central directory entries.
//!
//! A single entry is streamed straight from the stored archive (stored or deflated, never
//! extracted to disk) through a check that stops at the declared size and verifies the
//! CRC-32, so a lying header cannot inflate past what it declared.
use super::{BAD, ERROR, HIDDEN, Result, internal};
use bigit_storage::{LocalDisk, Storage, StorageKey};
use std::{
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};

/// Entries indexed per archive.
pub(crate) const MAX_ENTRIES: usize = 20_000;
/// Largest central directory read.
const MAX_DIRECTORY: u64 = 16 * 1024 * 1024;
/// Largest entry served (the archive cap).
const MAX_ENTRY_SIZE: u64 = 1 << 30;
const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const EOCD64_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const CDH_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const LOCAL_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
/// Smallest central directory header.
const CDH_LEN: usize = 46;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    /// Uncompressed size (`None` for synthesized directories).
    pub(crate) size: Option<u64>,
    pub(crate) dir: bool,
    pub(crate) method: u16,
    pub(crate) flags: u16,
    pub(crate) crc32: u32,
    pub(crate) compressed: u64,
    /// Offset of the local file header.
    pub(crate) offset: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Listing {
    pub(crate) entries: Vec<Entry>,
    pub(crate) truncated: bool,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// Whether an entry name is a safe relative path.
pub(crate) fn safe_name(name: &str) -> bool {
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    !trimmed.is_empty()
        && name.len() <= 4096
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && !(name.len() >= 2 && name.as_bytes()[1] == b':')
        && trimmed
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Fills 32-bit sentinel values from the ZIP64 extended information extra field.
fn zip64_extra(extra: &[u8], size: &mut u64, compressed: &mut u64, offset: &mut u64) -> Result<()> {
    let wanted = [*size, *compressed, *offset]
        .iter()
        .filter(|v| **v == u64::from(u32::MAX))
        .count();
    if wanted == 0 {
        return Ok(());
    }
    let mut i = 0;
    while i + 4 <= extra.len() {
        let id = u16_at(extra, i).ok_or(BAD)?;
        let len = usize::from(u16_at(extra, i + 2).ok_or(BAD)?);
        let data = extra.get(i + 4..i + 4 + len).ok_or(BAD)?;
        if id == 0x0001 {
            let mut at = 0;
            for v in [size, compressed, offset] {
                if *v == u64::from(u32::MAX) {
                    *v = u64_at(data, at).ok_or(BAD)?;
                    at += 8;
                }
            }
            return Ok(());
        }
        i += 4 + len;
    }
    Err(BAD)
}

/// Walks every central directory entry, validating its name; `f` sees each entry and
/// returns `false` to stop early.
fn walk(directory: &[u8], total: u64, mut f: impl FnMut(Entry) -> bool) -> Result<()> {
    if total > (directory.len() / CDH_LEN) as u64 {
        return Err(BAD);
    }
    let mut i = 0;
    for _ in 0..total {
        if directory.get(i..i + 4) != Some(&CDH_SIG[..]) {
            return Err(BAD);
        }
        let flags = u16_at(directory, i + 8).ok_or(BAD)?;
        let method = u16_at(directory, i + 10).ok_or(BAD)?;
        let crc32 = u32_at(directory, i + 16).ok_or(BAD)?;
        let mut compressed = u64::from(u32_at(directory, i + 20).ok_or(BAD)?);
        let mut size = u64::from(u32_at(directory, i + 24).ok_or(BAD)?);
        let name_len = usize::from(u16_at(directory, i + 28).ok_or(BAD)?);
        let extra_len = usize::from(u16_at(directory, i + 30).ok_or(BAD)?);
        let comment_len = usize::from(u16_at(directory, i + 32).ok_or(BAD)?);
        let mut offset = u64::from(u32_at(directory, i + 42).ok_or(BAD)?);
        let name = directory
            .get(i + CDH_LEN..i + CDH_LEN + name_len)
            .ok_or(BAD)?;
        let name = std::str::from_utf8(name).map_err(|_| BAD)?;
        if !safe_name(name) {
            return Err(BAD);
        }
        let extra_start = i + CDH_LEN + name_len;
        let extra = directory
            .get(extra_start..extra_start + extra_len)
            .ok_or(BAD)?;
        zip64_extra(extra, &mut size, &mut compressed, &mut offset)?;
        let entry = Entry {
            name: name.to_owned(),
            size: Some(size),
            dir: name.ends_with('/'),
            method,
            flags,
            crc32,
            compressed,
            offset,
        };
        if !f(entry) {
            return Ok(());
        }
        i = extra_start + extra_len + comment_len;
    }
    Ok(())
}

/// Parses the central directory: every entry is validated, the first [`MAX_ENTRIES`]
/// are indexed.
pub(crate) fn parse_directory(directory: &[u8], total: u64) -> Result<Listing> {
    let mut entries = Vec::new();
    walk(directory, total, |e| {
        if entries.len() < MAX_ENTRIES {
            entries.push(e);
        }
        true
    })?;
    Ok(Listing {
        entries,
        truncated: total > MAX_ENTRIES as u64,
    })
}

/// The end of central directory: entry count, directory size and offset.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Eocd {
    Found(u64, u64, u64),
    /// ZIP64: the ZIP64 end-of-central-directory record is at this offset.
    Zip64(u64),
}

/// Finds the end-of-central-directory record in `tail` (the end of the file).
pub(crate) fn find_eocd(tail: &[u8]) -> Result<Eocd> {
    if tail.len() < 22 {
        return Err(BAD);
    }
    let pos = (0..=tail.len() - 22)
        .rev()
        .find(|&p| tail[p..p + 4] == EOCD_SIG)
        .ok_or(BAD)?;
    if pos >= 20 && tail[pos - 20..pos - 16] == LOCATOR_SIG {
        return Ok(Eocd::Zip64(u64_at(tail, pos - 12).ok_or(BAD)?));
    }
    let total = u64::from(u16_at(tail, pos + 10).ok_or(BAD)?);
    let size = u64::from(u32_at(tail, pos + 12).ok_or(BAD)?);
    let offset = u64::from(u32_at(tail, pos + 16).ok_or(BAD)?);
    if size == 0xffff_ffff || offset == 0xffff_ffff {
        // ZIP64 sentinels without a ZIP64 record.
        return Err(BAD);
    }
    Ok(Eocd::Found(total, size, offset))
}

/// Parses a ZIP64 end-of-central-directory record: `(entries, dir size, dir offset)`.
pub(crate) fn parse_eocd64(record: &[u8]) -> Result<(u64, u64, u64)> {
    if record.get(0..4) != Some(&EOCD64_SIG[..]) {
        return Err(BAD);
    }
    Ok((
        u64_at(record, 32).ok_or(BAD)?,
        u64_at(record, 40).ok_or(BAD)?,
        u64_at(record, 48).ok_or(BAD)?,
    ))
}

/// Reads the central directory of the archive at `key`: `(directory, entries, file)`.
async fn directory(
    storage: &LocalDisk,
    key: &StorageKey,
) -> Result<(Vec<u8>, u64, bigit_storage::ObjectReader<tokio::fs::File>)> {
    let mut object = storage.open(key).await.map_err(internal)?.ok_or(HIDDEN)?;
    let len = object.size;
    let file = &mut object.reader;
    let tail_len = len.min(65_535 + 22 + 20);
    file.seek(std::io::SeekFrom::Start(len - tail_len))
        .await
        .map_err(internal)?;
    let mut tail = vec![0u8; usize::try_from(tail_len).map_err(|_| ERROR)?];
    file.read_exact(&mut tail).await.map_err(|_| BAD)?;
    let (total, size, offset) = match find_eocd(&tail)? {
        Eocd::Found(t, s, o) => (t, s, o),
        Eocd::Zip64(at) => {
            if at.checked_add(56).is_none_or(|end| end > len) {
                return Err(BAD);
            }
            file.seek(std::io::SeekFrom::Start(at))
                .await
                .map_err(internal)?;
            let mut record = [0u8; 56];
            file.read_exact(&mut record).await.map_err(|_| BAD)?;
            parse_eocd64(&record)?
        }
    };
    if size > MAX_DIRECTORY || offset.checked_add(size).is_none_or(|end| end > len) {
        return Err(BAD);
    }
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(internal)?;
    let mut dir = vec![0u8; usize::try_from(size).map_err(|_| ERROR)?];
    file.read_exact(&mut dir).await.map_err(|_| BAD)?;
    Ok((dir, total, object))
}

/// Reads and validates the archive stored at `key`.
pub(crate) async fn read(storage: &LocalDisk, key: &StorageKey) -> Result<Listing> {
    let (dir, total, _) = directory(storage, key).await?;
    tokio::task::spawn_blocking(move || parse_directory(&dir, total))
        .await
        .map_err(internal)?
}

pub(crate) async fn validate(storage: &LocalDisk, key: &StorageKey) -> Result<()> {
    read(storage, key).await.map(|_| ())
}

/// An entry's content: its uncompressed size and a stream that fails rather than yield
/// more (or other) bytes than the directory declared.
pub(crate) struct EntryStream {
    pub(crate) size: u64,
    pub(crate) reader: Pin<Box<dyn AsyncRead + Send>>,
}

/// Opens the file entry `path` of the archive at `key` for streaming. Missing entries
/// and directories are `404`; encrypted entries or other methods than stored and
/// deflate are `400`.
pub(crate) async fn open_entry(
    storage: &LocalDisk,
    key: &StorageKey,
    path: &str,
) -> Result<EntryStream> {
    let (dir, total, object) = directory(storage, key).await?;
    let wanted = path.to_owned();
    let entry = tokio::task::spawn_blocking(move || {
        let mut found = None;
        walk(&dir, total, |e| {
            if e.name == wanted {
                found = Some(e);
                false
            } else {
                true
            }
        })
        .map(|()| found)
    })
    .await
    .map_err(internal)??
    .ok_or(HIDDEN)?;
    let size = entry.size.unwrap_or(0);
    if entry.dir {
        return Err(HIDDEN);
    }
    if entry.flags & 1 != 0
        || !matches!(entry.method, 0 | 8)
        || size > MAX_ENTRY_SIZE
        || (entry.method == 0 && entry.compressed != size)
    {
        return Err(BAD);
    }
    let len = object.size;
    let mut file = object.reader;
    if entry.offset.checked_add(30).is_none_or(|end| end > len) {
        return Err(BAD);
    }
    file.seek(std::io::SeekFrom::Start(entry.offset))
        .await
        .map_err(internal)?;
    let mut local = [0u8; 30];
    file.read_exact(&mut local).await.map_err(|_| BAD)?;
    if local[..4] != LOCAL_SIG {
        return Err(BAD);
    }
    let skip =
        u64::from(u16_at(&local, 26).ok_or(BAD)?) + u64::from(u16_at(&local, 28).ok_or(BAD)?);
    let start = entry.offset + 30 + skip;
    if start
        .checked_add(entry.compressed)
        .is_none_or(|end| end > len)
    {
        return Err(BAD);
    }
    file.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(internal)?;
    let raw = file.take(entry.compressed);
    let inner: Pin<Box<dyn AsyncRead + Send>> = if entry.method == 8 {
        Box::pin(async_compression::tokio::bufread::DeflateDecoder::new(
            tokio::io::BufReader::new(raw),
        ))
    } else {
        Box::pin(raw)
    };
    Ok(EntryStream {
        size,
        reader: Box::pin(Checked {
            inner,
            left: size,
            crc: crc32fast::Hasher::new(),
            expected: entry.crc32,
        }),
    })
}

/// Passes through at most `left` bytes and checks the CRC-32 at the end.
struct Checked {
    inner: Pin<Box<dyn AsyncRead + Send>>,
    left: u64,
    crc: crc32fast::Hasher,
    expected: u32,
}

impl AsyncRead for Checked {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let this = &mut *self;
        match this.inner.as_mut().poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {}
            other => return other,
        }
        let new = &buf.filled()[before..];
        let invalid = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_owned());
        if new.is_empty() {
            if this.left != 0 || this.crc.clone().finalize() != this.expected {
                return Poll::Ready(Err(invalid("artifact entry is corrupt")));
            }
            return Poll::Ready(Ok(()));
        }
        let n = new.len() as u64;
        if n > this.left {
            // An error reports no bytes read.
            buf.set_filled(before);
            return Poll::Ready(Err(invalid("artifact entry exceeds its declared size")));
        }
        this.left -= n;
        this.crc.update(new);
        Poll::Ready(Ok(()))
    }
}

/// The direct children of `dir` (`""` for the root), directories first.
pub(crate) fn children(listing: &Listing, dir: &str) -> Vec<Entry> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{}/", dir.trim_end_matches('/'))
    };
    let mut out: Vec<Entry> = Vec::new();
    for e in &listing.entries {
        let Some(rest) = e.name.strip_prefix(&prefix) else {
            continue;
        };
        let rest = rest.trim_end_matches('/');
        if rest.is_empty() {
            continue;
        }
        let (name, dir) = match rest.split_once('/') {
            Some((first, _)) => (first, true),
            None => (rest, e.dir),
        };
        let path = format!("{prefix}{name}");
        if out.iter().any(|o| o.name == path) {
            continue;
        }
        out.push(Entry {
            name: path,
            size: if dir { None } else { e.size },
            dir,
            ..e.clone()
        });
    }
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str, extra: &[u8], sizes: u32) -> Vec<u8> {
        let mut h = CDH_SIG.to_vec();
        h.extend_from_slice(&[0u8; 16]);
        h.extend_from_slice(&sizes.to_le_bytes());
        h.extend_from_slice(&sizes.to_le_bytes());
        h.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
        h.extend_from_slice(&u16::try_from(extra.len()).unwrap().to_le_bytes());
        h.extend_from_slice(&[0u8; 10]);
        h.extend_from_slice(&sizes.to_le_bytes());
        h.extend_from_slice(name.as_bytes());
        h.extend_from_slice(extra);
        h
    }

    fn archive(names: &[&str]) -> (Vec<u8>, u64) {
        let dir: Vec<u8> = names.iter().flat_map(|n| header(n, &[], 5)).collect();
        (dir, names.len() as u64)
    }

    #[test]
    fn zip_slip_names_are_rejected() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "a\\b",
            "C:/x",
            "a//b",
            "./a",
            "a\u{1}b",
        ] {
            let (dir, n) = archive(&[bad]);
            assert_eq!(parse_directory(&dir, n), Err(BAD), "{bad}");
        }
        let (dir, n) = archive(&["bin/", "bin/app", "README.md"]);
        let listing = parse_directory(&dir, n).unwrap();
        assert_eq!(listing.entries.len(), 3);
        let root = children(&listing, "");
        assert_eq!(root[0].name, "bin");
        assert!(root[0].dir);
        assert_eq!(root[1].name, "README.md");
        assert_eq!(children(&listing, "bin")[0].name, "bin/app");
    }

    #[test]
    fn every_entry_is_validated_but_only_some_indexed() {
        let mut names: Vec<String> = (0..MAX_ENTRIES + 5).map(|i| format!("f{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let (dir, n) = archive(&refs);
        let listing = parse_directory(&dir, n).unwrap();
        assert!(listing.truncated);
        assert_eq!(listing.entries.len(), MAX_ENTRIES);
        // An unsafe name past the indexed entries still rejects the archive.
        names.push("../escape".into());
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let (dir, n) = archive(&refs);
        assert_eq!(parse_directory(&dir, n), Err(BAD));
        // A count larger than the directory can hold.
        assert_eq!(parse_directory(&dir, u64::MAX), Err(BAD));
    }

    #[test]
    fn zip64_records_and_extra_fields_are_read() {
        // Exactly 65 535 entries without ZIP64 is a plain archive.
        let mut eocd = EOCD_SIG.to_vec();
        eocd.extend_from_slice(&[0u8; 6]);
        eocd.extend_from_slice(&0xffffu16.to_le_bytes());
        eocd.extend_from_slice(&10u32.to_le_bytes());
        eocd.extend_from_slice(&20u32.to_le_bytes());
        eocd.extend_from_slice(&[0u8; 2]);
        assert_eq!(find_eocd(&eocd), Ok(Eocd::Found(0xffff, 10, 20)));
        // Sentinels without a ZIP64 record are refused.
        let mut bad = eocd.clone();
        bad[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(find_eocd(&bad), Err(BAD));
        // A locator before the record points at the ZIP64 record.
        let mut locator = LOCATOR_SIG.to_vec();
        locator.extend_from_slice(&[0u8; 4]);
        locator.extend_from_slice(&1234u64.to_le_bytes());
        locator.extend_from_slice(&1u32.to_le_bytes());
        locator.extend_from_slice(&bad);
        assert_eq!(find_eocd(&locator), Ok(Eocd::Zip64(1234)));
        let mut record = EOCD64_SIG.to_vec();
        record.extend_from_slice(&[0u8; 28]);
        record.extend_from_slice(&70_000u64.to_le_bytes());
        record.extend_from_slice(&4096u64.to_le_bytes());
        record.extend_from_slice(&8192u64.to_le_bytes());
        assert_eq!(parse_eocd64(&record), Ok((70_000, 4096, 8192)));
        assert_eq!(parse_eocd64(&[0u8; 56]), Err(BAD));
        // ZIP64 extra: sizes and offset replace the sentinels.
        let mut extra = 0x0001u16.to_le_bytes().to_vec();
        extra.extend_from_slice(&24u16.to_le_bytes());
        for v in [5_000_000_000u64, 4_000_000_000, 7] {
            extra.extend_from_slice(&v.to_le_bytes());
        }
        let dir = header("big.bin", &extra, u32::MAX);
        let listing = parse_directory(&dir, 1).unwrap();
        let e = &listing.entries[0];
        assert_eq!(
            (e.size, e.compressed, e.offset),
            (Some(5_000_000_000), 4_000_000_000, 7)
        );
        // Sentinels without the extra field are invalid.
        assert_eq!(parse_directory(&header("x", &[], u32::MAX), 1), Err(BAD));
    }

    #[tokio::test]
    async fn checked_stream_enforces_size_and_crc() {
        async fn drain(data: &'static [u8], size: u64, crc: u32) -> std::io::Result<Vec<u8>> {
            let mut c = Checked {
                inner: Box::pin(data),
                left: size,
                crc: crc32fast::Hasher::new(),
                expected: crc,
            };
            let mut out = Vec::new();
            c.read_to_end(&mut out).await.map(|_| out)
        }
        let crc = crc32fast::hash(b"hello");
        assert_eq!(drain(b"hello", 5, crc).await.unwrap(), b"hello");
        assert!(drain(b"hello world", 5, crc).await.is_err());
        assert!(drain(b"hell", 5, crc).await.is_err());
        assert!(drain(b"hellp", 5, crc).await.is_err());
    }
}
