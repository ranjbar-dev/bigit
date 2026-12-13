//! Reading a zip archive's central directory, without decompressing anything.
//!
//! Artifacts are browsed from the central directory only, so a zip bomb costs nothing:
//! sizes are reported, never inflated. Entry names are checked for path traversal
//! (zip-slip): absolute paths, `..` and `.` segments, backslashes, drive letters and
//! control characters make the archive invalid. The directory size and entry count are
//! capped.
use super::{BAD, ERROR, Result, internal};
use bigit_storage::{LocalDisk, Storage, StorageKey};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// Entries indexed per archive.
pub(crate) const MAX_ENTRIES: usize = 20_000;
/// Largest central directory read.
const MAX_DIRECTORY: u64 = 16 * 1024 * 1024;
const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const CDH_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    /// Uncompressed size (`None` for ZIP64 entries whose size is not in the record).
    pub(crate) size: Option<u64>,
    pub(crate) dir: bool,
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

/// Parses the central directory of `data`'s archive: `tail` is the end of the file
/// (containing the end-of-central-directory record) and `read_dir(offset, len)` returns
/// the directory bytes.
pub(crate) fn parse_directory(directory: &[u8], total: usize) -> Result<Listing> {
    let mut entries = Vec::new();
    let mut i = 0;
    for _ in 0..total.min(MAX_ENTRIES) {
        if directory.get(i..i + 4) != Some(&CDH_SIG[..]) {
            return Err(BAD);
        }
        let size = u32_at(directory, i + 24).ok_or(BAD)?;
        let name_len = usize::from(u16_at(directory, i + 28).ok_or(BAD)?);
        let extra_len = usize::from(u16_at(directory, i + 30).ok_or(BAD)?);
        let comment_len = usize::from(u16_at(directory, i + 32).ok_or(BAD)?);
        let name = directory.get(i + 46..i + 46 + name_len).ok_or(BAD)?;
        let name = std::str::from_utf8(name).map_err(|_| BAD)?;
        if !safe_name(name) {
            return Err(BAD);
        }
        entries.push(Entry {
            name: name.to_owned(),
            size: (size != u32::MAX).then_some(u64::from(size)),
            dir: name.ends_with('/'),
        });
        i += 46 + name_len + extra_len + comment_len;
    }
    Ok(Listing {
        entries,
        truncated: total > MAX_ENTRIES,
    })
}

/// Finds the end-of-central-directory record in `tail`: `(entries, dir size, dir offset)`.
pub(crate) fn find_eocd(tail: &[u8]) -> Result<(usize, u64, u64)> {
    if tail.len() < 22 {
        return Err(BAD);
    }
    let pos = (0..=tail.len() - 22)
        .rev()
        .find(|&p| tail[p..p + 4] == EOCD_SIG)
        .ok_or(BAD)?;
    let total = usize::from(u16_at(tail, pos + 10).ok_or(BAD)?);
    let size = u64::from(u32_at(tail, pos + 12).ok_or(BAD)?);
    let offset = u64::from(u32_at(tail, pos + 16).ok_or(BAD)?);
    if total == 0xffff || size == 0xffff_ffff || offset == 0xffff_ffff {
        // ZIP64 archives (more than 65 535 entries or 4 GiB) exceed the artifact cap.
        return Err(BAD);
    }
    Ok((total, size, offset))
}

/// Reads and validates the archive stored at `key`.
pub(crate) async fn read(storage: &LocalDisk, key: &StorageKey) -> Result<Listing> {
    let object = storage
        .open(key)
        .await
        .map_err(internal)?
        .ok_or(super::HIDDEN)?;
    let mut file = object.reader;
    let len = object.size;
    let tail_len = len.min(65_535 + 22);
    file.seek(std::io::SeekFrom::Start(len - tail_len))
        .await
        .map_err(internal)?;
    let mut tail = vec![0u8; usize::try_from(tail_len).map_err(|_| ERROR)?];
    file.read_exact(&mut tail).await.map_err(|_| BAD)?;
    let (total, size, offset) = find_eocd(&tail)?;
    if size > MAX_DIRECTORY || offset.checked_add(size).is_none_or(|end| end > len) {
        return Err(BAD);
    }
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(internal)?;
    let mut dir = vec![0u8; usize::try_from(size).map_err(|_| ERROR)?];
    file.read_exact(&mut dir).await.map_err(|_| BAD)?;
    parse_directory(&dir, total)
}

pub(crate) async fn validate(storage: &LocalDisk, key: &StorageKey) -> Result<()> {
    read(storage, key).await.map(|_| ())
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
        });
    }
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(names: &[&str]) -> (Vec<u8>, usize) {
        let mut dir = Vec::new();
        for n in names {
            dir.extend_from_slice(&CDH_SIG);
            dir.extend_from_slice(&[0u8; 20]);
            dir.extend_from_slice(&5u32.to_le_bytes());
            dir.extend_from_slice(&u16::try_from(n.len()).unwrap().to_le_bytes());
            dir.extend_from_slice(&[0u8; 16]);
            dir.extend_from_slice(n.as_bytes());
        }
        (dir, names.len())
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
    fn entry_count_is_capped_and_zip64_refused() {
        let names: Vec<String> = (0..MAX_ENTRIES + 5).map(|i| format!("f{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let (dir, n) = archive(&refs);
        let listing = parse_directory(&dir, n).unwrap();
        assert!(listing.truncated);
        assert_eq!(listing.entries.len(), MAX_ENTRIES);
        let mut eocd = EOCD_SIG.to_vec();
        eocd.extend_from_slice(&[0u8; 6]);
        eocd.extend_from_slice(&0xffffu16.to_le_bytes());
        eocd.extend_from_slice(&[0u8; 10]);
        assert_eq!(find_eocd(&eocd), Err(BAD));
    }
}
