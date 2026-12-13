//! Detached signature verification over Git's exact canonical commit bytes.
use crate::repo;
use ssh_key::{HashAlg, PublicKey, SshSig};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

pub enum Proof {
    Unsigned,
    Ssh {
        fingerprint: String,
        email: String,
    },
    OpenPgp {
        email: String,
        signature: Vec<u8>,
        message: Vec<u8>,
    },
    Invalid,
}
pub fn inspect_at(root: &Path, sha: &str, quarantine: Option<&Path>) -> io::Result<Proof> {
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Proof::Invalid);
    }
    let mut cmd = repo::command(root);
    if let Some(dir) = quarantine {
        cmd.env("GIT_OBJECT_DIRECTORY", dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join("objects"));
    }
    let mut child = cmd
        .args(["cat-file", "commit", sha])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut raw = Vec::new();
    let result = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no git output"))?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut raw);
    if result.is_err() || raw.len() > 4 * 1024 * 1024 {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(Proof::Invalid);
    }
    if !child.wait()?.success() {
        return Ok(Proof::Invalid);
    }
    Ok(parse(&raw))
}

fn parse(raw: &[u8]) -> Proof {
    let hash = gix::hash::Kind::Sha1;
    let Ok(commit) = gix::objs::CommitRef::from_bytes(raw, hash) else {
        return Proof::Invalid;
    };
    let Ok(committer) = commit.committer() else {
        return Proof::Invalid;
    };
    let Ok(email) = std::str::from_utf8(committer.email) else {
        return Proof::Invalid;
    };
    let email = email.to_owned();
    let Ok(signature) = gix::objs::CommitRefIter::signature(raw, hash) else {
        return Proof::Invalid;
    };
    let Some((sig, data)) = signature else {
        return Proof::Unsigned;
    };
    let message = data.to_bstring();
    if sig.starts_with(b"-----BEGIN PGP SIGNATURE-----") {
        return Proof::OpenPgp {
            email,
            signature: sig.to_vec(),
            message: message.to_vec(),
        };
    }
    let Ok(sig) = SshSig::from_pem(&sig[..]) else {
        return Proof::Invalid;
    };
    let key = PublicKey::new(sig.public_key().clone(), "");
    if key.verify("git", &message, &sig).is_err() {
        return Proof::Invalid;
    }
    Proof::Ssh {
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        email,
    }
}

/// Each verifier receives only the public key being tested, without a user keyring.
pub fn verify_pgp(key: &str, signature: &[u8], message: &[u8]) -> io::Result<bool> {
    let home = tempfile::tempdir()?;
    fs::write(home.path().join("key.asc"), key)?;
    fs::write(home.path().join("sig.asc"), signature)?;
    fs::write(home.path().join("commit"), message)?;
    let mut cmd = Command::new("sqv");
    cmd.env_clear();
    for name in ["PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    let mut child = cmd
        .current_dir(home.path())
        .env("HOME", home.path())
        .args(["--keyring", "key.asc", "sig.asc", "commit"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    match child.wait_timeout(Duration::from_secs(5))? {
        Some(status) => Ok(status.success()),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            Ok(false)
        }
    }
}
