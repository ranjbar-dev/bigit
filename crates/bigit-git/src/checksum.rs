//! SHA-256 checksums of a commit's files, in the format `sha256sum -c` reads.
//!
//! Every file is read back in full and its Git object ID is recomputed from the bytes that
//! are hashed, so a manifest is only produced for content that still matches the commit.
use crate::{
    read::{Error, bounded},
    repo::command,
};
use gix::ObjectId;
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

const TREE_LIMIT: usize = 16 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(120);

/// Lowercase hexadecimal SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes))
}
fn hex(digest: impl AsRef<[u8]>) -> String {
    use std::fmt::Write;
    digest
        .as_ref()
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// One manifest line. Like `sha256sum`, a name with a backslash or a newline is escaped
/// and its line starts with a backslash, so a file name can never forge another entry.
fn line(out: &mut Vec<u8>, digest: &str, path: &[u8]) {
    let escaped = path.iter().any(|b| matches!(b, b'\\' | b'\n'));
    if escaped {
        out.push(b'\\');
    }
    out.extend_from_slice(digest.as_bytes());
    out.extend_from_slice(b"  ");
    for b in path {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b => out.push(*b),
        }
    }
    out.push(b'\n');
}

/// The `SHA256SUMS` manifest of every regular file in `commit`. Symbolic links and
/// submodules have no content of their own and are left out.
///
/// [`Error::Corrupt`] when a stored file is missing, unreadable or does not match its
/// object ID; [`Error::Limit`] when the tree or the time it takes is too large.
pub fn manifest(root: &Path, commit: ObjectId) -> Result<Vec<u8>, Error> {
    let tree = bounded(
        command(root).args(["ls-tree", "-r", "-z", "--full-tree", &commit.to_string()]),
        TREE_LIMIT,
    )?;
    let mut files = Vec::new();
    for row in tree.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let tab = row.iter().position(|b| *b == b'\t').ok_or(Error::Storage)?;
        let mut meta = row[..tab].split(|b| *b == b' ');
        let (mode, id) = (meta.next(), meta.nth(1).ok_or(Error::Storage)?);
        if mode.is_some_and(|m| m.starts_with(b"100")) {
            let id = ObjectId::from_hex(id).map_err(|_| Error::Storage)?;
            files.push((id, &row[tab + 1..]));
        }
    }
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = command(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Storage);
    };
    let result = std::thread::scope(|scope| {
        // Requests go from their own thread: Git blocks on output while we would on input.
        let ids = files.iter().map(|(id, _)| *id).collect::<Vec<_>>();
        scope.spawn(move || {
            for id in ids {
                if writeln!(input, "{id}").is_err() {
                    break;
                }
            }
        });
        let result = hash(&files, BufReader::with_capacity(64 * 1024, output));
        // Also unblocks the writer when hashing stopped early.
        let _ = child.kill();
        result
    });
    child.wait()?;
    result
}

fn hash(files: &[(ObjectId, &[u8])], mut output: impl BufRead) -> Result<Vec<u8>, Error> {
    let start = Instant::now();
    let mut manifest = Vec::new();
    let mut buffer = vec![0; 64 * 1024];
    for (id, path) in files {
        let mut header = String::new();
        output
            .by_ref()
            .take(128)
            .read_line(&mut header)
            .map_err(|_| Error::Corrupt)?;
        let mut size = header
            .trim_end()
            .strip_prefix(&format!("{id} blob "))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Error::Corrupt)?;
        let mut object = gix::hash::hasher(gix::hash::Kind::Sha1);
        object.update(format!("blob {size}\0").as_bytes());
        let mut digest = Sha256::new();
        while size > 0 {
            if start.elapsed() > DEADLINE {
                return Err(Error::Limit);
            }
            let want = buffer
                .len()
                .min(usize::try_from(size).unwrap_or(usize::MAX));
            let read = output
                .read(&mut buffer[..want])
                .map_err(|_| Error::Corrupt)?;
            if read == 0 {
                return Err(Error::Corrupt);
            }
            object.update(&buffer[..read]);
            digest.update(&buffer[..read]);
            size -= read as u64;
        }
        let mut end = [0];
        output.read_exact(&mut end).map_err(|_| Error::Corrupt)?;
        if object.try_finalize().ok().as_ref() != Some(id) {
            return Err(Error::Corrupt);
        }
        line(&mut manifest, &hex(digest.finalize()), path);
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(content: &[u8]) -> ObjectId {
        let mut h = gix::hash::hasher(gix::hash::Kind::Sha1);
        h.update(format!("blob {}\0", content.len()).as_bytes());
        h.update(content);
        h.try_finalize().unwrap()
    }
    fn batch(id: ObjectId, content: &[u8]) -> Vec<u8> {
        let mut out = format!("{id} blob {}\n", content.len()).into_bytes();
        out.extend_from_slice(content);
        out.push(b'\n');
        out
    }

    #[test]
    fn hashes_files_and_escapes_names() {
        let (a, b) = (id(b"abc"), id(b""));
        let stream = [batch(a, b"abc"), batch(b, b"")].concat();
        let out = hash(&[(a, b"src/a b.txt"), (b, b"x\\y\nz")], &stream[..]).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  src/a b.txt\n\
             \\e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  x\\\\y\\nz\n"
        );
    }

    #[test]
    fn refuses_content_that_does_not_match_its_object_id() {
        let a = id(b"abc");
        for stream in [
            batch(a, b"abd"),
            batch(a, b"abc")[..45].to_vec(),
            format!("{a} missing\n").into_bytes(),
            vec![],
        ] {
            assert!(matches!(
                hash(&[(a, b"a")], &stream[..]),
                Err(Error::Corrupt)
            ));
        }
    }
}
