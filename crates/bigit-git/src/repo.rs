//! Bare repositories have immutable ID-based names. Initialization publishes only complete directories.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::Builder;

pub fn command(path: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.env_clear();
    for k in ["PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
        if let Some(v) = env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("LC_ALL", "C")
        .env("GIT_ALLOW_PROTOCOL", "git:http:https")
        .arg("-C")
        .arg(path)
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.git.allow=always",
            "-c",
            "protocol.http.allow=always",
            "-c",
            "protocol.https.allow=always",
        ])
        .stdin(Stdio::null());
    cmd
}

pub fn root() -> PathBuf {
    env::var_os("BIGIT__REPO_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/repos"))
}

pub fn ensure(project_id: i64) -> io::Result<PathBuf> {
    ensure_at(&root(), project_id)
}

fn directory(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(io::Error::other("unsafe repository directory"));
    }
    Ok(())
}

fn check(path: &Path) -> io::Result<()> {
    directory(path)?;
    for child in ["HEAD", "config"] {
        if !fs::symlink_metadata(path.join(child))?
            .file_type()
            .is_file()
        {
            return Err(io::Error::other("invalid bare repository"));
        }
    }
    directory(&path.join("objects"))?;
    directory(&path.join("refs"))
}

pub fn ensure_at(root: &Path, project_id: i64) -> io::Result<PathBuf> {
    initialize(root, project_id, None)
}

pub struct Seed {
    pub name: String,
    pub readme: bool,
    pub license: Option<String>,
    pub gitignore: Option<String>,
    pub username: String,
    pub email: String,
}

fn object(cmd: &mut Command, content: &[u8]) -> io::Result<String> {
    use std::io::{Seek, Write};
    let mut file = tempfile::tempfile()?;
    file.write_all(content)?;
    file.rewind()?;
    let result = cmd.stdin(file).output()?;
    let id = String::from_utf8_lossy(&result.stdout).trim().to_owned();
    if result.status.success() && bigit_core::refs::oid(&id) {
        Ok(id)
    } else {
        Err(io::Error::other("could not write Git object"))
    }
}
fn seed(path: &Path, options: &Seed) -> io::Result<()> {
    let mut files = std::collections::BTreeMap::new();
    if options.readme {
        files.insert("README.md", format!("# {}\n", options.name));
    }
    if let Some(name) = &options.license {
        files.insert(
            "LICENSE",
            match name.as_str() {
                "MIT" => include_str!("MIT.txt")
                    .replace(
                        "[year]",
                        &time::OffsetDateTime::now_utc().year().to_string(),
                    )
                    .replace("[copyright holder]", &options.username),
                "Apache-2.0" => include_str!("Apache-2.0.txt").into(),
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            },
        );
    }
    if let Some(name) = &options.gitignore {
        files.insert(
            ".gitignore",
            match name.as_str() {
                "Rust" => "/target/\n**/*.rs.bk\n",
                "Node" => "node_modules/\n.next/\ndist/\n.env\n*.log\n",
                "Python" => "__pycache__/\n*.py[cod]\n.venv/\n.pytest_cache/\ndist/\n.env\n",
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            }
            .into(),
        );
    }
    if files.is_empty() {
        return Ok(());
    }
    let mut entries = String::new();
    for (name, bytes) in files {
        let blob = object(
            command(path).args(["hash-object", "-w", "--stdin"]),
            bytes.as_bytes(),
        )?;
        entries.push_str(&format!("100644 blob {blob}\t{name}\n"));
    }
    let tree = object(command(path).arg("mktree"), entries.as_bytes())?;
    let commit = object(
        command(path)
            .env("GIT_AUTHOR_NAME", &options.username)
            .env("GIT_AUTHOR_EMAIL", &options.email)
            .env("GIT_COMMITTER_NAME", &options.username)
            .env("GIT_COMMITTER_EMAIL", &options.email)
            .args(["commit-tree", &tree]),
        b"Initial commit\n",
    )?;
    if !command(path)
        .args([
            "update-ref",
            "refs/heads/main",
            &commit,
            bigit_core::refs::ZERO,
        ])
        .status()?
        .success()
    {
        return Err(io::Error::other("cannot set initial ref"));
    }
    Ok(())
}
/// What a bare repository stores. The location depends only on the kind and the owning
/// row's ID: `<shard>/<id>.git` (project), `<shard>/<id>.wiki.git` (project wiki) and
/// `snippets/<shard>/<id>.git` (snippet), with `shard = id % 256` as three digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Project,
    Wiki,
    Snippet,
}

/// The bare repository of `kind` for `id` under `root`, created (empty, default branch
/// `main`) when it does not exist yet.
pub fn ensure_kind_at(root: &Path, kind: Kind, id: i64) -> io::Result<PathBuf> {
    create(root, kind, id, None)
}

/// Like [`ensure_kind_at`] under the configured repository root.
pub fn ensure_kind(kind: Kind, id: i64) -> io::Result<PathBuf> {
    ensure_kind_at(&root(), kind, id)
}

pub fn initialize(root: &Path, project_id: i64, options: Option<&Seed>) -> io::Result<PathBuf> {
    create(root, Kind::Project, project_id, options)
}

fn create(root: &Path, kind: Kind, project_id: i64, options: Option<&Seed>) -> io::Result<PathBuf> {
    if project_id < 1 || !root.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid repository location",
        ));
    }
    fs::create_dir_all(root)?;
    directory(root)?;
    let base = if kind == Kind::Snippet {
        let base = root.join("snippets");
        fs::create_dir_all(&base)?;
        directory(&base)?;
        base
    } else {
        root.to_path_buf()
    };
    let shard = base.join(format!("{:03}", project_id % 256));
    fs::create_dir_all(&shard)?;
    directory(&shard)?;
    let dest = shard.join(match kind {
        Kind::Wiki => format!("{project_id}.wiki.git"),
        Kind::Project | Kind::Snippet => format!("{project_id}.git"),
    });
    match fs::symlink_metadata(&dest) {
        Ok(_) => {
            if options.is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            check(&dest)?;
            return Ok(dest);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let staging = Builder::new().prefix(".init-").tempdir_in(&shard)?;
    let path = staging.path();
    if !command(path)
        .args([
            "init",
            "--quiet",
            "--bare",
            "--template=",
            "--initial-branch=main",
            "--object-format=sha1",
            ".",
        ])
        .status()?
        .success()
    {
        return Err(io::Error::other("could not initialize repository"));
    }
    for (k, v) in [
        ("core.hooksPath", "disabled-hooks"),
        ("receive.fsckObjects", "true"),
        ("transfer.fsckObjects", "true"),
        ("receive.maxInputSize", "2g"),
        ("receive.autogc", "false"),
        ("gc.auto", "0"),
        ("uploadpack.allowFilter", "false"),
    ] {
        if !command(path)
            .args(["config", "--local", k, v])
            .status()?
            .success()
        {
            return Err(io::Error::other("repository configuration failed"));
        }
    }
    if let Some(seed_options) = options {
        seed(path, seed_options)?;
    }
    check(path)?;
    if let Err(e) = fs::rename(path, &dest)
        && (options.is_some() || !dest.try_exists()?)
    {
        return Err(e);
    }
    check(&dest)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_creation_is_atomic() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        std::thread::scope(|scope| {
            let handles = (0..4)
                .map(|_| scope.spawn(|| ensure_at(root.path(), 258)))
                .collect::<Vec<_>>();
            for handle in handles {
                assert_eq!(
                    handle.join().unwrap().unwrap(),
                    root.path().join("002/258.git")
                )
            }
        });
        let wiki = ensure_kind_at(root.path(), Kind::Wiki, 258)?;
        assert_eq!(wiki, root.path().join("002/258.wiki.git"));
        let snippet = ensure_kind_at(root.path(), Kind::Snippet, 258)?;
        assert_eq!(snippet, root.path().join("snippets/002/258.git"));
        assert_eq!(
            fs::read_to_string(snippet.join("HEAD"))?.trim(),
            "ref: refs/heads/main"
        );
        let path = ensure_at(root.path(), 258)?;
        assert_eq!(
            fs::read_to_string(path.join("HEAD"))?.trim(),
            "ref: refs/heads/main"
        );
        assert_eq!(
            command(&path)
                .args(["config", "--get", "receive.fsckObjects"])
                .output()?
                .stdout,
            b"true\n"
        );
        assert!(ensure_at(root.path(), 0).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn shard_must_not_be_a_symlink() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let elsewhere = tempfile::tempdir()?;
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("001"))?;
        assert!(ensure_at(root.path(), 1).is_err());
        assert!(!elsewhere.path().join("1.git").exists());
        Ok(())
    }
}
