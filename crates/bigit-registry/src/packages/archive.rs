//! Inspection of `.tgz` package archives (npm tarballs, `.crate` files) without ever
//! extracting them: the gzip stream is inflated under a byte cap, tar headers are read
//! one by one, file data is skipped (except for two small, capped files the format needs:
//! the manifest and, for npm, the README). Callers run this on a blocking thread.
//!
//! Refused: anything that is not gzip + tar, more than `max_entries` entries or
//! `max_inflated` bytes, absolute paths, `..`/`.`/empty segments, backslashes, NUL or
//! control characters, links, devices and FIFOs, duplicate paths, and entries outside
//! the single top-level directory the format requires.
use std::{
    cell::Cell,
    io::{self, Read},
    rc::Rc,
};

/// Caps for one archive.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Inflated bytes (headers and data).
    pub max_inflated: u64,
    /// Tar entries.
    pub max_entries: u32,
    /// Bytes kept of the manifest or README.
    pub max_capture: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_inflated: 1 << 30,
            max_entries: 100_000,
            max_capture: 1 << 20,
        }
    }
}

/// What the archive must look like.
#[derive(Debug, Clone)]
pub enum Layout {
    /// npm: one top-level directory (npm writes `package/`) holding `package.json`.
    Npm,
    /// cargo: everything under `<name>-<version>/`, which holds `Cargo.toml`.
    Cargo {
        /// `<name>-<version>`.
        root: String,
    },
}

/// What was found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inspection {
    pub entries: u32,
    pub inflated: u64,
    /// `package.json` (npm) or `Cargo.toml` (cargo).
    pub manifest: Option<Vec<u8>>,
    /// The top-level README of an npm package (lossy UTF-8, capped).
    pub readme: Option<String>,
}

/// Why an archive was refused. The messages are shown to package clients.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ArchiveError {
    #[error("the archive is not a gzip-compressed tar file")]
    NotGzip,
    #[error("the archive is corrupt")]
    Corrupt,
    #[error("the archive expands to more than {0} bytes")]
    TooLarge(u64),
    #[error("the archive has more than {0} entries")]
    TooManyEntries(u32),
    #[error("the archive contains an unsafe path")]
    UnsafePath,
    #[error("the archive contains links or special files")]
    UnsupportedEntry,
    #[error("the archive contains a path twice")]
    Duplicate,
    #[error("{0}")]
    Layout(&'static str),
    #[error("the {0} file is larger than the limit")]
    ManifestTooLarge(&'static str),
}

/// Inflated-byte counter that fails past the cap (and remembers that it did, so the
/// error can be told apart from corruption).
struct Capped<R> {
    inner: R,
    read: Rc<Cell<u64>>,
    cap: u64,
    exceeded: Rc<Cell<bool>>,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        let total = self.read.get() + n as u64;
        self.read.set(total);
        if total > self.cap {
            self.exceeded.set(true);
            return Err(io::Error::other("inflated size cap"));
        }
        Ok(n)
    }
}

/// The entry paths seen so far, kept as 128-bit SHA-256 prefixes: 16 bytes per entry
/// whatever the path length (entries may be up to 4 KiB, so full paths could take some
/// 400 MiB at the entry cap). An accidental collision is out of reach (2^64 work) and
/// would only refuse an archive, never accept one.
#[derive(Default)]
struct SeenPaths(std::collections::HashSet<[u8; 16]>);

impl SeenPaths {
    /// False when `path` was seen before.
    fn insert(&mut self, parts: &[&str]) -> bool {
        use sha2::Digest as _;
        let mut hasher = sha2::Sha256::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                hasher.update(b"/");
            }
            hasher.update(part.as_bytes());
        }
        let full: [u8; 32] = hasher.finalize().into();
        let mut key = [0u8; 16];
        key.copy_from_slice(&full[..16]);
        self.0.insert(key)
    }
}

/// Validate one entry path; returns its segments (a trailing `/` of a directory dropped).
fn segments(raw: &[u8], directory: bool) -> Result<Vec<&str>, ArchiveError> {
    let text = std::str::from_utf8(raw).map_err(|_| ArchiveError::UnsafePath)?;
    let text = if directory {
        text.strip_suffix('/').unwrap_or(text)
    } else {
        text
    };
    if text.is_empty()
        || text.len() > 4096
        || text.starts_with('/')
        || text.contains('\\')
        || text.chars().any(char::is_control)
        || text.as_bytes().get(1) == Some(&b':')
    {
        return Err(ArchiveError::UnsafePath);
    }
    let parts: Vec<&str> = text.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err(ArchiveError::UnsafePath);
    }
    Ok(parts)
}

fn is_readme(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "readme"
        || lower
            .strip_prefix("readme.")
            .is_some_and(|ext| matches!(ext, "md" | "markdown" | "txt" | "mkd" | "mdown"))
}

/// Inspect a `.tgz` read from `compressed`.
pub fn inspect<R: Read>(
    compressed: R,
    layout: &Layout,
    limits: Limits,
) -> Result<Inspection, ArchiveError> {
    let mut gz = flate2::read::GzDecoder::new(compressed);
    if gz.header().is_none() {
        // A read forces the header parse; a body that is not gzip fails here.
        let _ = gz.read(&mut [0u8; 0]);
        if gz.header().is_none() {
            return Err(ArchiveError::NotGzip);
        }
    }
    let read = Rc::new(Cell::new(0));
    let exceeded = Rc::new(Cell::new(false));
    let mut archive = tar::Archive::new(Capped {
        inner: gz,
        read: read.clone(),
        cap: limits.max_inflated,
        exceeded: exceeded.clone(),
    });
    let broken = || {
        if exceeded.get() {
            ArchiveError::TooLarge(limits.max_inflated)
        } else {
            ArchiveError::Corrupt
        }
    };
    let mut found = Inspection::default();
    let mut seen = SeenPaths::default();
    let mut top: Option<String> = match layout {
        Layout::Npm => None,
        Layout::Cargo { root } => Some(root.clone()),
    };
    for entry in archive.entries().map_err(|_| broken())? {
        let mut entry = entry.map_err(|_| broken())?;
        let kind = entry.header().entry_type();
        if kind == tar::EntryType::XGlobalHeader {
            continue;
        }
        found.entries += 1;
        if found.entries > limits.max_entries {
            return Err(ArchiveError::TooManyEntries(limits.max_entries));
        }
        let directory = kind.is_dir();
        if !(directory || kind.is_file() || kind == tar::EntryType::Continuous) {
            return Err(ArchiveError::UnsupportedEntry);
        }
        let raw = entry.path_bytes().into_owned();
        let parts = segments(&raw, directory)?;
        if !seen.insert(&parts) {
            return Err(ArchiveError::Duplicate);
        }
        match &top {
            Some(root) if parts[0] != root => {
                return Err(ArchiveError::Layout(match layout {
                    Layout::Npm => "the tarball must have a single top-level directory",
                    Layout::Cargo { .. } => {
                        "every file of the crate must be under <name>-<version>/"
                    }
                }));
            }
            Some(_) => {}
            None => top = Some(parts[0].to_owned()),
        }
        if directory || parts.len() != 2 {
            continue;
        }
        let size = entry.header().size().map_err(|_| ArchiveError::Corrupt)?;
        let wanted = match layout {
            Layout::Npm if parts[1] == "package.json" => Some("package.json"),
            Layout::Cargo { .. } if parts[1] == "Cargo.toml" => Some("Cargo.toml"),
            _ => None,
        };
        if let Some(what) = wanted {
            if size > limits.max_capture {
                return Err(ArchiveError::ManifestTooLarge(what));
            }
            let mut bytes = Vec::with_capacity(size as usize);
            entry.read_to_end(&mut bytes).map_err(|_| broken())?;
            found.manifest = Some(bytes);
        } else if matches!(layout, Layout::Npm) && found.readme.is_none() && is_readme(parts[1]) {
            let mut bytes = Vec::new();
            (&mut entry)
                .take(limits.max_capture)
                .read_to_end(&mut bytes)
                .map_err(|_| broken())?;
            found.readme = Some(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
    found.inflated = read.get();
    if found.entries == 0 {
        return Err(ArchiveError::Layout("the archive is empty"));
    }
    if found.manifest.is_none() {
        return Err(ArchiveError::Layout(match layout {
            Layout::Npm => "the tarball has no package.json in its top-level directory",
            Layout::Cargo { .. } => "the crate has no Cargo.toml in <name>-<version>/",
        }));
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    /// A raw ustar header for `path` (any bytes) with `size` and type flag.
    pub(crate) fn header(path: &[u8], size: u64, flag: u8) -> [u8; 512] {
        let mut h = [0u8; 512];
        h[..path.len()].copy_from_slice(path);
        h[100..107].copy_from_slice(b"0000644");
        h[108..115].copy_from_slice(b"0000000");
        h[116..123].copy_from_slice(b"0000000");
        let s = format!("{size:011o}");
        h[124..135].copy_from_slice(s.as_bytes());
        h[136..147].copy_from_slice(b"00000000000");
        h[156] = flag;
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
        h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        h
    }

    /// A gzip tar built from raw entries `(path, data, flag)`.
    pub(crate) fn tgz(entries: &[(&[u8], &[u8], u8)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (path, data, flag) in entries {
            tar.extend_from_slice(&header(path, data.len() as u64, *flag));
            tar.extend_from_slice(data);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
        tar.extend_from_slice(&[0u8; 1024]);
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    fn npm(entries: &[(&[u8], &[u8], u8)]) -> Result<Inspection, ArchiveError> {
        inspect(&tgz(entries)[..], &Layout::Npm, Limits::default())
    }

    #[test]
    fn npm_tarball() {
        let found = npm(&[
            (b"package/package.json", br#"{"name":"@a/b"}"#, b'0'),
            (b"package/README.md", b"# Hello", b'0'),
            (b"package/lib/", b"", b'5'),
            (b"package/lib/index.js", b"module.exports=1", b'0'),
        ])
        .unwrap();
        assert_eq!(found.entries, 4);
        assert_eq!(found.manifest.as_deref(), Some(&br#"{"name":"@a/b"}"#[..]));
        assert_eq!(found.readme.as_deref(), Some("# Hello"));
    }

    #[test]
    fn refuses_unsafe_archives() {
        let pj: (&[u8], &[u8], u8) = (b"package/package.json", b"{}", b'0');
        for (bad, expected) in [
            (&b"package/../../etc/passwd"[..], ArchiveError::UnsafePath),
            (b"/etc/passwd", ArchiveError::UnsafePath),
            (b"package/./x", ArchiveError::UnsafePath),
            (b"package//x", ArchiveError::UnsafePath),
            (b"package\\..\\x", ArchiveError::UnsafePath),
            (b"C:/x", ArchiveError::UnsafePath),
            (b"package/a\x01b", ArchiveError::UnsafePath),
            (b"package/\xff", ArchiveError::UnsafePath),
            (
                b"other/x",
                ArchiveError::Layout("the tarball must have a single top-level directory"),
            ),
            (b"package/package.json", ArchiveError::Duplicate),
        ] {
            assert_eq!(
                npm(&[pj, (bad, b"x", b'0')]).unwrap_err(),
                expected,
                "{bad:?}"
            );
        }
        assert_eq!(
            npm(&[pj, (b"package/link", b"", b'2')]).unwrap_err(),
            ArchiveError::UnsupportedEntry
        );
        assert_eq!(
            npm(&[pj, (b"package/hard", b"", b'1')]).unwrap_err(),
            ArchiveError::UnsupportedEntry
        );
        assert_eq!(
            npm(&[(b"package/index.js", b"1", b'0')]).unwrap_err(),
            ArchiveError::Layout("the tarball has no package.json in its top-level directory")
        );
        assert_eq!(
            inspect(&b"not gzip at all"[..], &Layout::Npm, Limits::default()).unwrap_err(),
            ArchiveError::NotGzip
        );
        // Truncated gzip.
        let full = tgz(&[pj]);
        assert!(inspect(&full[..full.len() / 2], &Layout::Npm, Limits::default()).is_err());
    }

    #[test]
    fn caps() {
        // A zip bomb in miniature: 4 MiB of zeros against a 1 MiB cap.
        let zeros = vec![0u8; 4 << 20];
        let bomb = tgz(&[
            (b"package/package.json", b"{}", b'0'),
            (b"package/zeros", &zeros, b'0'),
        ]);
        assert!(bomb.len() < 64 * 1024);
        let limits = Limits {
            max_inflated: 1 << 20,
            ..Limits::default()
        };
        assert_eq!(
            inspect(&bomb[..], &Layout::Npm, limits).unwrap_err(),
            ArchiveError::TooLarge(1 << 20)
        );
        let limits = Limits {
            max_entries: 1,
            ..Limits::default()
        };
        assert_eq!(npm_with(limits), Err(ArchiveError::TooManyEntries(1)));
        let limits = Limits {
            max_capture: 1,
            ..Limits::default()
        };
        assert_eq!(
            inspect(
                &tgz(&[(b"package/package.json", b"{}", b'0')])[..],
                &Layout::Npm,
                limits
            )
            .unwrap_err(),
            ArchiveError::ManifestTooLarge("package.json")
        );
    }

    fn npm_with(limits: Limits) -> Result<Inspection, ArchiveError> {
        let a = tgz(&[
            (b"package/package.json", b"{}", b'0'),
            (b"package/x", b"", b'0'),
        ]);
        inspect(&a[..], &Layout::Npm, limits).map(|_| Inspection::default())
    }

    #[test]
    fn duplicate_detection_keeps_fixed_size_keys() {
        // REG-8: the set holds 16 bytes per entry, whatever the path length.
        let long = "a".repeat(4000);
        let mut seen = SeenPaths::default();
        assert!(seen.insert(&["package", &long]));
        assert!(!seen.insert(&["package", &long]));
        assert!(seen.insert(&["package", &long, "x"]));
        assert!(seen.insert(&["package", "a"]));
        assert_eq!(seen.0.len(), 3);
        assert_eq!(std::mem::size_of::<[u8; 16]>(), 16);
        // Duplicate paths in an archive are still refused.
        let path = format!("package/{}", "d".repeat(90));
        assert_eq!(
            npm(&[
                (b"package/package.json", b"{}", b'0'),
                (path.as_bytes(), b"1", b'0'),
                (path.as_bytes(), b"2", b'0'),
            ])
            .unwrap_err(),
            ArchiveError::Duplicate
        );
    }

    #[test]
    fn crate_layout() {
        let layout = Layout::Cargo {
            root: "demo-1.0.0".into(),
        };
        let ok = tgz(&[
            (b"demo-1.0.0/Cargo.toml", b"[package]", b'0'),
            (b"demo-1.0.0/src/lib.rs", b"", b'0'),
        ]);
        assert!(inspect(&ok[..], &layout, Limits::default()).is_ok());
        let wrong = tgz(&[
            (b"demo-1.0.0/Cargo.toml", b"[package]", b'0'),
            (b"demo-1.0.1/src/lib.rs", b"", b'0'),
        ]);
        assert!(matches!(
            inspect(&wrong[..], &layout, Limits::default()),
            Err(ArchiveError::Layout(_))
        ));
        let missing = tgz(&[(b"demo-1.0.0/src/lib.rs", b"", b'0')]);
        assert!(matches!(
            inspect(&missing[..], &layout, Limits::default()),
            Err(ArchiveError::Layout(_))
        ));
    }
}
