//! Artifact and cache archives: path collection, zip (artifacts), tar+zstd
//! (cache), gzip (JUnit reports) and safe extraction.
//!
//! All functions here are blocking; callers run them in `spawn_blocking`.
//! Archives are written to and read from disk, never held in memory.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("zip: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("{0}")]
    Unsafe(String),
    #[error("{0}")]
    TooLarge(String),
    #[error("invalid pattern `{0}`")]
    Pattern(String),
}

/// Result of collecting paths for an archive.
#[derive(Debug, Default)]
pub struct Collected {
    /// Relative paths with `/` separators, sorted, parents before children.
    pub entries: Vec<String>,
    /// Human-readable warnings for the trace.
    pub warnings: Vec<String>,
}

/// Normalises a user pattern relative to the project directory. Returns `None`
/// for absolute paths or paths that leave the project.
pub fn normalize_pattern(p: &str) -> Option<String> {
    let p = p.trim();
    if p.is_empty() || p.starts_with('/') || p.starts_with('\\') || p.contains('\0') {
        return None;
    }
    if p.len() >= 2 && p.as_bytes()[1] == b':' {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split(['/', '\\']) {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            c => parts.push(c),
        }
    }
    if parts.is_empty() {
        return Some(String::new());
    }
    Some(parts.join("/"))
}

fn has_glob(p: &str) -> bool {
    p.contains(['*', '?', '[', '{'])
}

fn glob_set(patterns: &[String]) -> Result<GlobSet, ArchiveError> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        let Some(n) = normalize_pattern(p) else {
            continue;
        };
        let g = GlobBuilder::new(&n)
            .literal_separator(true)
            .build()
            .map_err(|_| ArchiveError::Pattern(p.clone()))?;
        b.add(g);
    }
    b.build().map_err(|e| ArchiveError::Pattern(e.to_string()))
}

fn rel_string(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_owned()),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// True when a parent directory of `rel` (inside `root`) is a symbolic link,
/// so that reading `root/rel` would leave the tree.
fn through_symlink(root: &Path, rel: &str) -> bool {
    let mut p = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        p.push(part);
        if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// Collects the files and directories matched by `patterns` (GitLab
/// `artifacts:paths` / `cache:paths` semantics: plain paths include whole
/// directories, globs use `**` for any depth), minus `exclude`.
pub fn collect(
    root: &Path,
    patterns: &[String],
    exclude: &[String],
) -> Result<Collected, ArchiveError> {
    let mut out = Collected::default();
    let mut set = BTreeSet::new();
    let excludes = glob_set(exclude)?;
    let excluded = |rel: &str| {
        if excludes.is_empty() {
            return false;
        }
        // A match on any ancestor excludes the whole subtree.
        let mut prefix = String::new();
        for (i, part) in rel.split('/').enumerate() {
            if i > 0 {
                prefix.push('/');
            }
            prefix.push_str(part);
            if excludes.is_match(&prefix) {
                return true;
            }
        }
        false
    };
    let add_tree = |set: &mut BTreeSet<String>, start: &Path| {
        for e in walkdir::WalkDir::new(start).follow_links(false) {
            let Ok(e) = e else { continue };
            if let Some(rel) = rel_string(root, e.path())
                && !rel.is_empty()
                && !excluded(&rel)
            {
                set.insert(rel);
            }
        }
    };
    let mut globs = Vec::new();
    for p in patterns {
        let Some(n) = normalize_pattern(p) else {
            out.warnings.push(format!(
                "{p}: path is outside the project directory, skipped"
            ));
            continue;
        };
        if has_glob(&n) {
            globs.push(n);
            continue;
        }
        if through_symlink(root, &n) {
            out.warnings
                .push(format!("{p}: path goes through a symbolic link, skipped"));
            continue;
        }
        let path = if n.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&n)
        };
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => add_tree(&mut set, &path),
            Ok(_) => {
                if !excluded(&n) {
                    set.insert(n);
                }
            }
            Err(_) => out.warnings.push(format!("{p}: no matching files")),
        }
    }
    if !globs.is_empty() {
        let matcher = glob_set(&globs)?;
        let mut matched = vec![false; globs.len()];
        let mut it = walkdir::WalkDir::new(root).follow_links(false).into_iter();
        while let Some(e) = it.next() {
            let Ok(e) = e else { continue };
            let Some(rel) = rel_string(root, e.path()) else {
                continue;
            };
            if rel.is_empty() {
                continue;
            }
            let hits = matcher.matches(&rel);
            if hits.is_empty() {
                continue;
            }
            for h in hits {
                matched[h] = true;
            }
            if e.file_type().is_dir() {
                add_tree(&mut set, e.path());
                it.skip_current_dir();
            } else if !excluded(&rel) {
                set.insert(rel);
            }
        }
        for (g, hit) in globs.iter().zip(matched) {
            if !hit {
                out.warnings.push(format!("{g}: no matching files"));
            }
        }
    }
    // Parents of every entry are implied; make sure they precede children.
    let mut with_parents = BTreeSet::new();
    for rel in &set {
        let mut prefix = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            with_parents.insert(prefix.clone());
        }
        with_parents.insert(rel.clone());
    }
    out.entries = with_parents.into_iter().collect();
    Ok(out)
}

/// Writes a zip archive of `entries` (relative to `root`) to `dest`. Symlinks
/// are skipped with a warning. Returns warnings.
pub fn write_zip(
    root: &Path,
    entries: &[String],
    dest: &Path,
) -> Result<Vec<String>, ArchiveError> {
    use zip::write::SimpleFileOptions;
    let mut warnings = Vec::new();
    let file = File::create(dest)?;
    let mut zip = zip::ZipWriter::new(BufWriter::new(file));
    for rel in entries {
        let path = root.join(rel);
        let meta = fs::symlink_metadata(&path)?;
        let mut opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            opts = opts.unix_permissions(meta.permissions().mode() & 0o777);
        }
        if meta.file_type().is_symlink() {
            warnings.push(format!("{rel}: symbolic link not archived"));
        } else if meta.is_dir() {
            zip.add_directory(format!("{rel}/"), opts)?;
        } else if meta.is_file() {
            opts = opts.large_file(meta.len() >= u32::MAX as u64);
            zip.start_file(rel.as_str(), opts)?;
            let mut f = File::open(&path)?;
            io::copy(&mut f, &mut zip)?;
        } else {
            warnings.push(format!("{rel}: not a regular file, skipped"));
        }
    }
    let mut w = zip.finish()?;
    w.flush()?;
    w.into_inner()
        .map_err(|e| ArchiveError::Io(e.into_error()))?
        .sync_all()?;
    Ok(warnings)
}

/// Writes the files of `entries` as concatenated gzip members (GitLab's
/// `artifact_format=gzip` for JUnit reports). Directories are skipped.
pub fn write_gzip_concat(
    root: &Path,
    entries: &[String],
    dest: &Path,
) -> Result<usize, ArchiveError> {
    let mut out = BufWriter::new(File::create(dest)?);
    let mut n = 0;
    for rel in entries {
        let path = root.join(rel);
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() {
            continue;
        }
        let mut enc = flate2::write::GzEncoder::new(&mut out, flate2::Compression::default());
        io::copy(&mut File::open(&path)?, &mut enc)?;
        enc.finish()?;
        n += 1;
    }
    out.flush()?;
    out.into_inner()
        .map_err(|e| ArchiveError::Io(e.into_error()))?
        .sync_all()?;
    Ok(n)
}

/// Writes a zstd-compressed tar of `entries` to `dest`. Symlinks are stored as
/// links, never followed.
pub fn write_tar_zst(root: &Path, entries: &[String], dest: &Path) -> Result<(), ArchiveError> {
    let file = File::create(dest)?;
    let enc = zstd::stream::write::Encoder::new(BufWriter::new(file), 3)?;
    let mut tar = tar::Builder::new(enc);
    tar.follow_symlinks(false);
    tar.mode(tar::HeaderMode::Deterministic);
    for rel in entries {
        tar.append_path_with_name(root.join(rel), rel)?;
    }
    let enc = tar.into_inner()?;
    let mut w = enc.finish()?;
    w.flush()?;
    w.into_inner()
        .map_err(|e| ArchiveError::Io(e.into_error()))?
        .sync_all()?;
    Ok(())
}

/// Makes sure `path`'s parent directory exists and resolves inside `root`
/// (no symlinked parent escaping it).
fn safe_parent(root_canon: &Path, path: &Path) -> Result<(), ArchiveError> {
    let parent = path
        .parent()
        .ok_or_else(|| ArchiveError::Unsafe("entry has no parent".into()))?;
    fs::create_dir_all(parent)?;
    let canon = parent.canonicalize()?;
    if !canon.starts_with(root_canon) {
        return Err(ArchiveError::Unsafe(format!(
            "{} resolves outside the target directory",
            path.display()
        )));
    }
    Ok(())
}

/// Removes an existing symlink at `path` so that writing cannot follow it.
fn unlink_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::remove_file(path),
        _ => Ok(()),
    }
}

/// Extracts a zip archive into `root`. Entries escaping `root`, through `..`,
/// absolute paths or symlinked parents, are refused; symlink entries are
/// skipped; the total extracted size is capped at `max` (zip bombs).
pub fn extract_zip(archive: &Path, root: &Path, max: u64) -> Result<Vec<String>, ArchiveError> {
    let mut warnings = Vec::new();
    fs::create_dir_all(root)?;
    let root_canon = root.canonicalize()?;
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
        let Some(rel) = entry.enclosed_name() else {
            return Err(ArchiveError::Unsafe(format!(
                "archive entry `{name}` escapes the target directory"
            )));
        };
        let dest = root.join(&rel);
        if entry.is_symlink() {
            warnings.push(format!("{name}: symbolic link not extracted"));
            continue;
        }
        if entry.is_dir() {
            safe_parent(&root_canon, &dest.join("x"))?;
            continue;
        }
        safe_parent(&root_canon, &dest)?;
        unlink_symlink(&dest)?;
        let mut out = File::create(&dest)?;
        let remaining = max.saturating_sub(total);
        let n = io::copy(&mut (&mut entry).take(remaining + 1), &mut out)?;
        total += n;
        if total > max {
            drop(out);
            let _ = fs::remove_file(&dest);
            return Err(ArchiveError::TooLarge(format!(
                "archive expands to more than {max} bytes"
            )));
        }
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(warnings)
}

/// Extracts a zstd-compressed tar into `root` with the same protections as
/// [`extract_zip`]. Regular files, directories and symlinks are restored;
/// hard links and special files are skipped.
pub fn extract_tar_zst(archive: &Path, root: &Path, max: u64) -> Result<Vec<String>, ArchiveError> {
    let mut warnings = Vec::new();
    fs::create_dir_all(root)?;
    let root_canon = root.canonicalize()?;
    let dec = zstd::stream::read::Decoder::new(File::open(archive)?)?;
    let mut tar = tar::Archive::new(dec);
    tar.set_overwrite(true);
    tar.set_preserve_permissions(false);
    tar.set_unpack_xattrs(false);
    let mut total: u64 = 0;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path: PathBuf = entry.path()?.into_owned();
        let display = path.display().to_string();
        if !path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(ArchiveError::Unsafe(format!(
                "archive entry `{display}` escapes the target directory"
            )));
        }
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink()) {
            warnings.push(format!("{display}: unsupported entry type, skipped"));
            continue;
        }
        total += entry.header().size().unwrap_or(0);
        if total > max {
            return Err(ArchiveError::TooLarge(format!(
                "archive expands to more than {max} bytes"
            )));
        }
        let dest = root.join(&path);
        safe_parent(&root_canon, &dest)?;
        if !kind.is_dir() {
            unlink_symlink(&dest)?;
        }
        // unpack_in re-checks containment and refuses writes through symlinks.
        if !entry.unpack_in(root)? {
            return Err(ArchiveError::Unsafe(format!(
                "archive entry `{display}` escapes the target directory"
            )));
        }
    }
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str, content: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }

    #[test]
    fn normalizes_patterns() {
        assert_eq!(normalize_pattern("./a/b/").as_deref(), Some("a/b"));
        assert_eq!(normalize_pattern("a/../b").as_deref(), Some("b"));
        assert_eq!(normalize_pattern("."), Some(String::new()));
        assert_eq!(normalize_pattern("../x"), None);
        assert_eq!(normalize_pattern("a/../../x"), None);
        assert_eq!(normalize_pattern("/etc/passwd"), None);
        assert_eq!(normalize_pattern("C:/x"), None);
    }

    #[cfg(unix)]
    #[test]
    fn never_reads_through_symlinks_out_of_the_tree() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "s3cret").unwrap();
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), root.join("file-link")).unwrap();
        fs::write(root.join("ok.txt"), "ok").unwrap();
        let c = collect(
            root,
            &[
                "link/secret".into(),
                "link".into(),
                "file-link".into(),
                "ok.txt".into(),
                "**/secret".into(),
            ],
            &[],
        )
        .unwrap();
        assert!(
            !c.entries.iter().any(|e| e == "link/secret"),
            "{:?}",
            c.entries
        );
        assert!(c.warnings.iter().any(|w| w.contains("symbolic link")));
        let zip_path = outside.path().join("out.zip");
        write_zip(root, &c.entries, &zip_path).unwrap();
        let mut z = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut buf = String::new();
            let _ = io::Read::read_to_string(&mut f, &mut buf);
            assert!(!buf.contains("s3cret"), "{:?}", f.name());
        }
        let tar_path = outside.path().join("out.tar.zst");
        write_tar_zst(root, &c.entries, &tar_path).unwrap();
        let raw = zstd::decode_all(File::open(&tar_path).unwrap()).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"s3cret"));
    }

    #[test]
    fn collects_paths_globs_and_excludes() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        touch(r, "target/release/app", "bin");
        touch(r, "target/debug/app", "dbg");
        touch(r, "reports/a.xml", "<a/>");
        touch(r, "reports/sub/b.xml", "<b/>");
        touch(r, "reports/sub/c.txt", "c");
        touch(r, "dist/x.log", "log");
        let c = collect(
            r,
            &[
                "target/release/app".into(),
                "reports/**/*.xml".into(),
                "dist/".into(),
                "missing".into(),
                "../outside".into(),
            ],
            &["dist/*.log".into()],
        )
        .unwrap();
        assert_eq!(
            c.entries,
            vec![
                "dist",
                "reports",
                "reports/a.xml",
                "reports/sub",
                "reports/sub/b.xml",
                "target",
                "target/release",
                "target/release/app"
            ]
        );
        assert!(c.warnings.iter().any(|w| w.starts_with("missing")));
        assert!(c.warnings.iter().any(|w| w.contains("outside")));
    }

    #[test]
    fn zip_round_trip_with_limits() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        touch(&src, "a/b.txt", "hello");
        touch(&src, "c.txt", "world");
        let c = collect(&src, &["a".into(), "c.txt".into()], &[]).unwrap();
        let zip_path = d.path().join("x.zip");
        write_zip(&src, &c.entries, &zip_path).unwrap();
        let out = d.path().join("out");
        extract_zip(&zip_path, &out, 1 << 20).unwrap();
        assert_eq!(fs::read_to_string(out.join("a/b.txt")).unwrap(), "hello");
        assert_eq!(fs::read_to_string(out.join("c.txt")).unwrap(), "world");
        // Too small a limit fails.
        let out2 = d.path().join("out2");
        assert!(matches!(
            extract_zip(&zip_path, &out2, 6),
            Err(ArchiveError::TooLarge(_))
        ));
    }

    #[test]
    fn zip_slip_is_refused() {
        use zip::write::SimpleFileOptions;
        let d = tempfile::tempdir().unwrap();
        let zip_path = d.path().join("evil.zip");
        let mut z = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        z.start_file("../../evil.txt", SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"pwned").unwrap();
        z.finish().unwrap();
        let out = d.path().join("out");
        assert!(matches!(
            extract_zip(&zip_path, &out, 1 << 20),
            Err(ArchiveError::Unsafe(_))
        ));
        assert!(!d.path().join("evil.txt").exists());
    }

    #[test]
    fn zip_bomb_is_capped() {
        use zip::write::SimpleFileOptions;
        let d = tempfile::tempdir().unwrap();
        let zip_path = d.path().join("bomb.zip");
        let mut z = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        z.start_file(
            "zeros",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..8 {
            z.write_all(&zeros).unwrap();
        }
        z.finish().unwrap();
        assert!(fs::metadata(&zip_path).unwrap().len() < 64 * 1024);
        let out = d.path().join("out");
        assert!(matches!(
            extract_zip(&zip_path, &out, 1 << 20),
            Err(ArchiveError::TooLarge(_))
        ));
        let written = fs::metadata(out.join("zeros"))
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(written <= (1 << 20) + 1);
    }

    #[test]
    fn tar_zst_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        touch(&src, "target/x/y.bin", "data");
        touch(&src, ".cargo/registry/z", "zz");
        let c = collect(&src, &["target/".into(), ".cargo/".into()], &[]).unwrap();
        let ar = d.path().join("cache.tar.zst");
        write_tar_zst(&src, &c.entries, &ar).unwrap();
        let out = d.path().join("out");
        extract_tar_zst(&ar, &out, 1 << 20).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("target/x/y.bin")).unwrap(),
            "data"
        );
        assert_eq!(
            fs::read_to_string(out.join(".cargo/registry/z")).unwrap(),
            "zz"
        );
        assert!(matches!(
            extract_tar_zst(&ar, &d.path().join("out2"), 3),
            Err(ArchiveError::TooLarge(_))
        ));
    }

    #[test]
    fn tar_with_parent_dir_entry_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let ar = d.path().join("evil.tar.zst");
        {
            let enc = zstd::stream::write::Encoder::new(File::create(&ar).unwrap(), 1).unwrap();
            let mut b = tar::Builder::new(enc);
            let data = b"pwned";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            // Write the raw name to bypass the builder's own path checks.
            {
                let name = b"../evil.txt";
                let gnu = h.as_gnu_mut().unwrap();
                gnu.name[..name.len()].copy_from_slice(name);
            }
            h.set_cksum();
            b.append(&h, &data[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let out = d.path().join("out");
        assert!(extract_tar_zst(&ar, &out, 1 << 20).is_err());
        assert!(!d.path().join("evil.txt").exists());
    }

    #[test]
    fn gzip_concat() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "r1.xml", "<one/>");
        touch(d.path(), "r2.xml", "<two/>");
        let dest = d.path().join("junit.gz");
        let n = write_gzip_concat(d.path(), &["r1.xml".into(), "r2.xml".into()], &dest).unwrap();
        assert_eq!(n, 2);
        let mut s = String::new();
        flate2::read::MultiGzDecoder::new(File::open(&dest).unwrap())
            .read_to_string(&mut s)
            .unwrap();
        assert_eq!(s, "<one/><two/>");
    }
}
